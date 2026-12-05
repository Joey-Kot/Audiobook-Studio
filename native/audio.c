#include <errno.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <libavutil/time.h>
#include <libswresample/swresample.h>

#define PCM_RATE 44100
#define IO_BUFFER 32768
#define DEADLINE_US (240LL * AV_TIME_BASE)

/* File ownership stays on the Rust side. The callbacks run synchronously. */
typedef struct {
    void *context;
    int (*read)(void *, uint8_t *, int);
    int (*write)(void *, const uint8_t *, int);
    int64_t (*seek)(void *, int64_t, int);
    int64_t (*size)(void *);
} AudioFile;

typedef struct {
    const uint8_t *data;
    int64_t length;
    int64_t position;
} MemoryInput;

typedef struct {
    const AudioFile *output;
    SwrContext *resampler;
    AVChannelLayout input_layout;
    enum AVSampleFormat input_format;
    int input_rate;
    uint8_t *buffer;
    unsigned int capacity;
    int64_t duration_us;
} DecodeAudio;

void studio_audio_quiet(void) {
    av_log_set_level(AV_LOG_QUIET);
}

static int expired(void *opaque) {
    return av_gettime_relative() >= *(const int64_t *)opaque;
}

static int result_code(int result, int64_t deadline) {
    if (result >= 0)
        return 0;
    return result == AVERROR_EXIT || expired(&deadline) ? 1 : 2;
}

static int read_memory(void *opaque, uint8_t *buffer, int size) {
    MemoryInput *input = opaque;
    int64_t remaining = input->length - input->position;
    if (remaining == 0)
        return AVERROR_EOF;
    if (remaining < size)
        size = (int)remaining;
    memcpy(buffer, input->data + input->position, (size_t)size);
    input->position += size;
    return size;
}

static int64_t seek_memory(void *opaque, int64_t offset, int whence) {
    MemoryInput *input = opaque;
    int64_t base;
    switch (whence & ~AVSEEK_FORCE) {
    case AVSEEK_SIZE: return input->length;
    case SEEK_SET: base = 0; break;
    case SEEK_CUR: base = input->position; break;
    case SEEK_END: base = input->length; break;
    default: return AVERROR(EINVAL);
    }
    if (offset < -base || offset > input->length - base)
        return AVERROR(EINVAL);
    return input->position = base + offset;
}

static int write_file(void *opaque, const uint8_t *buffer, int size) {
    const AudioFile *file = opaque;
    return file->write(file->context, buffer, size) == size ? size : AVERROR(EIO);
}

static int64_t seek_file(void *opaque, int64_t offset, int whence) {
    const AudioFile *file = opaque;
    whence &= ~AVSEEK_FORCE;
    int64_t position = whence == AVSEEK_SIZE ? file->size(file->context)
                                            : file->seek(file->context, offset, whence);
    return position < 0 ? AVERROR(EIO) : position;
}

static void free_io(AVIOContext **io) {
    if (*io != NULL) {
        av_freep(&(*io)->buffer);
        avio_context_free(io);
    }
}

static int deny_io(AVFormatContext *format, AVIOContext **output, const char *url,
                   int flags, AVDictionary **options) {
    (void)format;
    (void)output;
    (void)url;
    (void)flags;
    (void)options;
    return AVERROR(EACCES);
}

static int pcm_samples(DecodeAudio *audio, const AVFrame *frame) {
    int in_samples = frame ? frame->nb_samples : 0;
    int capacity = swr_get_out_samples(audio->resampler, in_samples);
    if (capacity <= 0)
        return capacity;
    if (capacity > INT_MAX / (int)sizeof(int16_t))
        return AVERROR(EINVAL);
    av_fast_malloc(&audio->buffer, &audio->capacity, (size_t)capacity * sizeof(int16_t));
    if (!audio->buffer)
        return AVERROR(ENOMEM);
    int samples = swr_convert(audio->resampler, &audio->buffer, capacity,
                             frame ? (const uint8_t * const *)frame->extended_data : NULL,
                             in_samples);
    if (samples <= 0)
        return samples;
    int bytes = samples * (int)sizeof(int16_t);
    return write_file((void *)audio->output, audio->buffer, bytes) < 0 ? AVERROR(EIO) : samples;
}

static int flush_pcm(DecodeAudio *audio) {
    int result = 0;
    if (audio->resampler)
        while ((result = pcm_samples(audio, NULL)) > 0) {}
    return result;
}

static int decoded_frame(DecodeAudio *audio, const AVFrame *frame) {
    if (frame->sample_rate <= 0 || frame->nb_samples < 0 || (frame->flags & AV_FRAME_FLAG_CORRUPT))
        return AVERROR_INVALIDDATA;
    audio->duration_us += av_rescale(frame->nb_samples, AV_TIME_BASE, frame->sample_rate);
    if (!audio->output)
        return 0;
    if (!audio->resampler || audio->input_rate != frame->sample_rate ||
        audio->input_format != frame->format ||
        av_channel_layout_compare(&audio->input_layout, &frame->ch_layout) != 0) {
        int result = flush_pcm(audio);
        if (result < 0)
            return result;
        swr_free(&audio->resampler);
        av_channel_layout_uninit(&audio->input_layout);
        result = av_channel_layout_copy(&audio->input_layout, &frame->ch_layout);
        if (result < 0)
            return result;
        audio->input_rate = frame->sample_rate;
        audio->input_format = frame->format;
        const AVChannelLayout mono = AV_CHANNEL_LAYOUT_MONO;
        result = swr_alloc_set_opts2(&audio->resampler, &mono, AV_SAMPLE_FMT_S16, PCM_RATE,
                                    &audio->input_layout, audio->input_format, audio->input_rate,
                                    0, NULL);
        if (result < 0)
            return result;
        result = swr_init(audio->resampler);
        if (result < 0)
            return result;
    }
    return pcm_samples(audio, frame);
}

static int decode_packet(AVCodecContext *decoder, AVPacket *packet, AVFrame *frame,
                         DecodeAudio *audio, int64_t *deadline) {
    int result = avcodec_send_packet(decoder, packet);
    if (result < 0)
        return result;
    while (!expired(deadline)) {
        result = avcodec_receive_frame(decoder, frame);
        if (result == AVERROR(EAGAIN) || result == AVERROR_EOF)
            return 0;
        if (result < 0)
            return result;
        result = decoded_frame(audio, frame);
        av_frame_unref(frame);
        if (result < 0)
            return result;
    }
    return AVERROR_EXIT;
}

int studio_audio_decode(const uint8_t *data, int64_t length, const char *container,
                        const AudioFile *pcm, int64_t *duration_us) {
    int result = AVERROR(ENOMEM);
    int64_t deadline = av_gettime_relative() + DEADLINE_US;
    MemoryInput memory = {data, length, 0};
    DecodeAudio audio = { .output = pcm };
    AVFormatContext *input = avformat_alloc_context();
    AVCodecContext *decoder = NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc();
    uint8_t *buffer = av_malloc(IO_BUFFER);
    AVIOContext *io = buffer ? avio_alloc_context(buffer, IO_BUFFER, 0, &memory,
                                                  read_memory, NULL, seek_memory) : NULL;
    if (!io)
        av_free(buffer);
    if (!input || !packet || !frame || !io)
        goto end;

    const AVInputFormat *format = av_find_input_format(container);
    if (!format) {
        result = AVERROR_DEMUXER_NOT_FOUND;
        goto end;
    }
    input->pb = io;
    input->flags |= AVFMT_FLAG_CUSTOM_IO;
    input->io_open = deny_io;
    input->interrupt_callback = (AVIOInterruptCB){expired, &deadline};
    result = avformat_open_input(&input, NULL, format, NULL);
    if (result < 0)
        goto end;
    result = avformat_find_stream_info(input, NULL);
    if (result < 0)
        goto end;

    unsigned int track = 0;
    while (track < input->nb_streams && input->streams[track]->codecpar->codec_type != AVMEDIA_TYPE_AUDIO)
        track++;
    if (track == input->nb_streams) {
        result = AVERROR_STREAM_NOT_FOUND;
        goto end;
    }
    const AVCodecParameters *params = input->streams[track]->codecpar;
    const AVCodec *codec = avcodec_find_decoder(params->codec_id);
    result = AVERROR_DECODER_NOT_FOUND;
    if (!codec)
        goto end;
    decoder = avcodec_alloc_context3(codec);
    result = AVERROR(ENOMEM);
    if (!decoder)
        goto end;
    result = avcodec_parameters_to_context(decoder, params);
    if (result < 0)
        goto end;
    decoder->err_recognition = AV_EF_CRCCHECK | AV_EF_EXPLODE;
    decoder->thread_count = 1;
    result = avcodec_open2(decoder, codec, NULL);
    if (result < 0)
        goto end;

    while ((result = av_read_frame(input, packet)) >= 0) {
        if (expired(&deadline)) {
            result = AVERROR_EXIT;
            goto end;
        }
        if (packet->stream_index == (int)track) {
            result = packet->flags & AV_PKT_FLAG_CORRUPT ? AVERROR_INVALIDDATA
                        : decode_packet(decoder, packet, frame, &audio, &deadline);
            if (result < 0)
                goto end;
        }
        av_packet_unref(packet);
    }
    if (result == AVERROR_EOF) {
        result = decode_packet(decoder, NULL, frame, &audio, &deadline);
        if (result >= 0)
            result = flush_pcm(&audio);
    }
    if (result >= 0)
        *duration_us = audio.duration_us;

end:
    swr_free(&audio.resampler);
    av_channel_layout_uninit(&audio.input_layout);
    av_free(audio.buffer);
    av_frame_free(&frame);
    av_packet_free(&packet);
    avcodec_free_context(&decoder);
    avformat_close_input(&input);
    free_io(&io);
    return result_code(result, deadline);
}

static int encode_frame(AVCodecContext *encoder, AVFormatContext *format, AVStream *track,
                        AVFrame *frame, AVPacket *packet) {
    int result = avcodec_send_frame(encoder, frame);
    if (result < 0)
        return result;
    while ((result = avcodec_receive_packet(encoder, packet)) >= 0) {
        av_packet_rescale_ts(packet, encoder->time_base, track->time_base);
        packet->stream_index = track->index;
        result = av_interleaved_write_frame(format, packet);
        if (result < 0)
            return result;
    }
    return result == AVERROR(EAGAIN) || result == AVERROR_EOF ? 0 : result;
}

static int read_pcm(const AudioFile *file, uint8_t *buffer, int size) {
    int offset = 0;
    while (offset < size) {
        int result = file->read(file->context, buffer + offset, size - offset);
        if (result < 0)
            return AVERROR(EIO);
        if (result == 0)
            break;
        offset += result;
    }
    return offset;
}

int studio_audio_encode_mp3(const AudioFile *pcm, const AudioFile *mp3) {
    int64_t deadline = av_gettime_relative() + DEADLINE_US;
    AVFormatContext *format = NULL;
    AVCodecContext *encoder = NULL;
    AVFrame *frame = NULL;
    AVPacket *packet = NULL;
    AVIOContext *io = NULL;
    int result = avformat_alloc_output_context2(&format, NULL, "mp3", NULL);
    if (result < 0)
        goto end;
    const AVCodec *codec = avcodec_find_encoder_by_name("libmp3lame");
    result = AVERROR_ENCODER_NOT_FOUND;
    if (!codec)
        goto end;
    encoder = avcodec_alloc_context3(codec);
    AVStream *track = avformat_new_stream(format, NULL);
    frame = av_frame_alloc();
    packet = av_packet_alloc();
    uint8_t *buffer = av_malloc(IO_BUFFER);
    io = buffer ? avio_alloc_context(buffer, IO_BUFFER, 1, (void *)mp3,
                                     NULL, write_file, seek_file) : NULL;
    if (!io)
        av_free(buffer);
    result = AVERROR(ENOMEM);
    if (!encoder || !track || !frame || !packet || !io)
        goto end;
    format->pb = io;
    format->flags |= AVFMT_FLAG_CUSTOM_IO;
    encoder->sample_fmt = AV_SAMPLE_FMT_S16P;
    encoder->sample_rate = PCM_RATE;
    av_channel_layout_default(&encoder->ch_layout, 1);
    encoder->time_base = (AVRational){1, PCM_RATE};
    encoder->flags |= AV_CODEC_FLAG_QSCALE;
    encoder->global_quality = 2 * FF_QP2LAMBDA;
    result = avcodec_open2(encoder, codec, NULL);
    if (result < 0)
        goto end;
    track->time_base = encoder->time_base;
    result = avcodec_parameters_from_context(track->codecpar, encoder);
    if (result < 0)
        goto end;
    result = avformat_write_header(format, NULL);
    if (result < 0)
        goto end;

    frame->format = encoder->sample_fmt;
    frame->sample_rate = PCM_RATE;
    av_channel_layout_default(&frame->ch_layout, 1);
    frame->nb_samples = encoder->frame_size;
    result = av_frame_get_buffer(frame, 0);
    if (result < 0)
        goto end;
    const int frame_bytes = encoder->frame_size * (int)sizeof(int16_t);
    int64_t position = 0;
    while (!expired(&deadline)) {
        result = av_frame_make_writable(frame);
        if (result < 0)
            goto end;
        int bytes = read_pcm(pcm, frame->data[0], frame_bytes);
        result = bytes < 0 ? bytes : AVERROR_INVALIDDATA;
        if (bytes < 0 || bytes % (int)sizeof(int16_t))
            goto end;
        if (bytes == 0)
            break;
        frame->nb_samples = bytes / (int)sizeof(int16_t);
        frame->pts = position;
        position += frame->nb_samples;
        result = encode_frame(encoder, format, track, frame, packet);
        if (result < 0)
            goto end;
        if (bytes < frame_bytes)
            break;
    }
    if (expired(&deadline)) {
        result = AVERROR_EXIT;
        goto end;
    }
    if (position == 0) {
        result = AVERROR_INVALIDDATA;
        goto end;
    }
    result = encode_frame(encoder, format, track, NULL, packet);
    if (result >= 0)
        result = av_write_trailer(format);
    if (result >= 0) {
        avio_flush(io);
        result = io->error;
    }

end:
    av_frame_free(&frame);
    av_packet_free(&packet);
    avcodec_free_context(&encoder);
    avformat_free_context(format);
    free_io(&io);
    return result_code(result, deadline);
}

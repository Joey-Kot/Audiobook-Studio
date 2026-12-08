use super::ChapterTitles;
use regex::Regex;
use std::{collections::HashSet, ops::Range, sync::LazyLock};

const DIGITS: &str = "0-9０-９零〇一二三四五六七八九两兩壹贰貳弍叁參肆伍陆陸柒捌玖十拾百佰千仟万萬";
const SEPARATORS: &[char] = &[':', '：', '、', '.', '．', '-', '－', '–', '—', '·'];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Level {
    Volume,
    Chapter,
    Section,
    Outline,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Number {
    level: Level,
    value: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    Clear,
    Layout,
    Numbering,
}

struct Heading<'a> {
    label: &'a str,
    start: usize,
    end: usize,
    number: Option<Number>,
    evidence: Evidence,
}

impl Heading<'_> {
    fn level(&self) -> Option<Level> {
        self.number.map(|number| number.level)
    }

    fn follows(&self, previous: &Self, max_step: u32) -> bool {
        self.number
            .zip(previous.number)
            .is_some_and(|(next, last)| {
                next.level == last.level
                    && next
                        .value
                        .checked_sub(last.value)
                        .is_some_and(|step| (1..=max_step).contains(&step))
            })
    }
}

pub(super) fn detect(text: &str, titles: ChapterTitles) -> Vec<(String, Range<usize>)> {
    let mut headings = scan(text);
    skip_contents(text, &mut headings);
    let mut accepted: Vec<_> = headings
        .iter()
        .map(|heading| heading.evidence == Evidence::Clear)
        .collect();
    for level in [Level::Volume, Level::Chapter, Level::Section] {
        support_numbered(text, &headings, level, &mut accepted);
    }
    select_levels(text, &headings, &mut accepted);

    let mut headings = headings
        .into_iter()
        .zip(accepted)
        .filter_map(|(heading, accept)| accept.then_some(heading))
        .peekable();
    let mut boundaries = Vec::new();
    let mut prefix_start = None;
    while let Some(heading) = headings.next() {
        let start = prefix_start.take().unwrap_or(heading.start);
        // Keep repeated title lines and adjacent volume headers with their chapter's text.
        if headings.peek().is_some_and(|next| {
            gap(text, &heading, next).is_empty()
                && (heading.label == next.label || heading.level() == Some(Level::Volume))
        }) {
            prefix_start = Some(start);
        } else {
            boundaries.push((heading.label, start));
        }
    }
    match boundaries.first_mut() {
        Some((_, start)) if trim_line(&text[..*start]).is_empty() => *start = 0,
        Some(_) => boundaries.insert(0, (titles.preface, 0)),
        None => boundaries.push((titles.body, 0)),
    }
    let ends = boundaries.iter().skip(1).map(|&(_, start)| start);
    boundaries
        .iter()
        .zip(ends.chain(std::iter::once(text.len())))
        .map(|(&(label, start), end)| (label.to_owned(), start..end))
        .collect()
}

fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut start = 0;
    std::iter::from_fn(move || {
        let rest = &text[start..];
        if rest.is_empty() {
            return None;
        }
        let size = rest
            .find(['\r', '\n', '\u{000c}'])
            .map_or(rest.len(), |at| {
                at + if rest[at..].starts_with("\r\n") { 2 } else { 1 }
            });
        let line = (start, &rest[..size]);
        start += size;
        Some(line)
    })
}

fn trim_line(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
}

fn indent(text: &str) -> usize {
    text.trim_start_matches('\u{feff}')
        .chars()
        .take_while(|ch| ch.is_whitespace())
        .count()
}

fn heading_label(text: &str) -> (&str, bool) {
    let mut label = trim_line(text);
    let markdown = label.trim_start_matches(['#', '＃']);
    let mut marked = markdown.len() != label.len();
    if marked {
        label = markdown.trim_start();
        let trimmed = label.trim_end_matches(['#', '＃']);
        if trimmed.ends_with(char::is_whitespace) {
            label = trimmed.trim_end();
        }
    }
    for (open, close) in [("**", "**"), ("【", "】"), ("[", "]"), ("［", "］")] {
        if let Some(inner) = label
            .strip_prefix(open)
            .and_then(|tail| tail.strip_suffix(close))
        {
            label = inner.trim();
            marked = true;
            break;
        }
    }
    (label, marked)
}

fn scan(text: &str) -> Vec<Heading<'_>> {
    let mut candidates = Vec::new();
    let mut lines = lines(text).peekable();
    let mut blank_before = true;
    let mut page_break_before = false;
    while let Some((start, raw)) = lines.next() {
        let (label, marked) = heading_label(raw);
        let previous_blank = blank_before;
        blank_before = trim_line(raw).is_empty();
        let follows_break = page_break_before;
        let ends_page = raw.ends_with('\u{000c}');
        page_break_before = ends_page || (page_break_before && blank_before);
        if label.is_empty() || label.chars().take(181).count() > 180 {
            continue;
        }
        let end = start + raw.len();
        if !marked
            && label.chars().all(is_decimal)
            && (follows_break
                || ends_page
                || text[end..]
                    .chars()
                    .take_while(|ch| ch.is_whitespace())
                    .any(|ch| ch == '\u{000c}'))
        {
            continue;
        }
        let next = lines.peek().map_or("", |&(_, line)| line);
        let isolated = previous_blank && (trim_line(next).is_empty() || indent(next) > indent(raw));
        let Some((number, evidence)) = classify(label, marked, isolated, start == 0) else {
            continue;
        };
        candidates.push(Heading {
            label,
            start,
            end,
            number,
            evidence,
        });
    }
    candidates
}

fn classify(
    label: &str,
    marked: bool,
    isolated: bool,
    first_line: bool,
) -> Option<(Option<Number>, Evidence)> {
    if let Some((mut number, mut suffix)) = numbered(label) {
        if number.level == Level::Volume
            && let Some((next, tail)) = numbered(strip_separator(suffix))
            && next.level != Level::Volume
        {
            (number, suffix) = (next, tail);
        }
        return title_evidence(suffix, marked, isolated || first_line)
            .map(|evidence| (Some(number), evidence));
    }
    if named(label) {
        return Some((None, Evidence::Clear));
    }
    if !marked && !isolated {
        return None;
    }
    let (value, suffix) = outline(label)?;
    let separated = suffix.is_empty()
        || suffix.starts_with(char::is_whitespace)
        || suffix.starts_with(SEPARATORS);
    if !separated
        || suffix
            .strip_prefix(SEPARATORS)
            .is_some_and(|tail| tail.starts_with(is_decimal))
    {
        return None;
    }
    title_evidence(suffix, marked, isolated)?;
    Some((
        Some(Number {
            level: Level::Outline,
            value,
        }),
        if marked {
            Evidence::Clear
        } else {
            Evidence::Numbering
        },
    ))
}

fn numbered(label: &str) -> Option<(Number, &str)> {
    static WEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)^(chapter|chapitre|kapitel|capitolo|part|partie|teil|parte|
            book|volume|tome|band|libro|section|abschnitt|sezione)\s+",
        )
        .unwrap()
    });
    if let Some(tail) = label.strip_prefix('第') {
        let (value, tail) = outline(tail.trim_start())?;
        let tail = tail.trim_start();
        let unit = tail.chars().next()?;
        let suffix = &tail[unit.len_utf8()..];
        if matches!(
            (unit, suffix.chars().next()),
            ('节' | '節', Some('课' | '課')) | ('回', Some('合'))
        ) {
            return None;
        }
        let level = match unit {
            '卷' | '部' | '篇' => Level::Volume,
            '节' | '節' => Level::Section,
            '章' | '回' | '话' | '話' | '集' | '幕' => Level::Chapter,
            _ => return None,
        };
        return Some((Number { level, value }, suffix));
    }
    if let Some(tail) = label.strip_prefix('卷') {
        let (value, suffix) = outline(tail.trim_start())?;
        return Some((
            Number {
                level: Level::Volume,
                value,
            },
            suffix,
        ));
    }
    let found = WEST.captures(label)?;
    let level = match found.get(1)?.as_str().to_ascii_lowercase().as_str() {
        "chapter" | "chapitre" | "kapitel" | "capitolo" => Level::Chapter,
        "section" | "abschnitt" | "sezione" => Level::Section,
        _ => Level::Volume,
    };
    let (value, suffix) = western_number(&label[found.get(0)?.end()..])?;
    if !suffix.is_empty()
        && !suffix.starts_with(char::is_whitespace)
        && !suffix.starts_with(SEPARATORS)
    {
        return None;
    }
    // Decimal numbers and outline sublevels.
    if suffix
        .strip_prefix(['.', '．'])
        .is_some_and(|tail| tail.starts_with(is_decimal))
    {
        return None;
    }
    Some((Number { level, value }, suffix))
}

fn named(label: &str) -> bool {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?ix)^(?:序章|序幕|序言|前言|楔子|引子|引言|终章|終章|尾声|尾聲|后记|後記|
            番外(?:篇)?(?:\s*[{DIGITS}]+)?|附录|附錄|序|跋|
            preface|foreword|prologue|epilogue|afterword|appendix|introduction|
            préface|avant-propos|épilogue|postface|vorwort|prolog|epilog|nachwort|anhang|
            prefazione|prologo|epilogo|postfazione|まえがき|はじめに|プロローグ|エピローグ|あとがき|おわりに)")).unwrap()
    });
    NAMED.find(label).is_some_and(|name| {
        let suffix = &label[name.end()..];
        let tail = suffix.trim_start();
        tail.is_empty()
            || tail.starts_with(SEPARATORS)
            || (tail.starts_with(['（', '(']) && tail.ends_with(['）', ')']))
            || (label.starts_with("番外")
                && suffix.starts_with(char::is_whitespace)
                && title_evidence(suffix, false, false) == Some(Evidence::Clear))
    })
}

fn strip_separator(tail: &str) -> &str {
    tail.trim_start()
        .trim_start_matches(SEPARATORS)
        .trim_start()
}

fn title_evidence(suffix: &str, marked: bool, isolated: bool) -> Option<Evidence> {
    let tail = suffix.trim_start();
    let title = strip_separator(tail);
    if title.is_empty() || marked {
        return Some(Evidence::Clear);
    }
    let delimiter = tail.starts_with(SEPARATORS);
    let separated = delimiter || suffix.len() != tail.len();
    let prose = title.contains(['。', '，', '；', ';', ','])
        || title.ends_with(['.', '！', '？', '!', '?']);
    let compact =
        title.chars().take(25).count() <= 24 && title.split_whitespace().take(8).count() < 8;
    if !separated && (!compact || prose) {
        return None;
    }
    if delimiter {
        return Some(Evidence::Clear);
    }
    if ["of ", "in ", "is ", "was "]
        .iter()
        .any(|prefix| tail.starts_with(prefix))
    {
        return Some(Evidence::Numbering);
    }
    if separated && !prose {
        return Some(Evidence::Clear);
    }
    Some(if isolated {
        Evidence::Layout
    } else {
        Evidence::Numbering
    })
}

fn outline(text: &str) -> Option<(u32, &str)> {
    let end = text
        .find(|ch| digit(ch).is_none() && unit(ch).is_none())
        .unwrap_or(text.len());
    Some((parse_number(&text[..end])?, &text[end..]))
}

fn is_decimal(ch: char) -> bool {
    matches!(ch, '0'..='9' | '０'..='９')
}

fn digit(ch: char) -> Option<u32> {
    Some(match ch {
        '0'..='9' => ch as u32 - '0' as u32,
        '０'..='９' => ch as u32 - '０' as u32,
        '零' | '〇' => 0,
        '一' | '壹' => 1,
        '二' | '两' | '兩' | '贰' | '貳' | '弍' => 2,
        '三' | '叁' | '參' => 3,
        '四' | '肆' => 4,
        '五' | '伍' => 5,
        '六' | '陆' | '陸' => 6,
        '七' | '柒' => 7,
        '八' | '捌' => 8,
        '九' | '玖' => 9,
        _ => return None,
    })
}

fn unit(ch: char) -> Option<u32> {
    Some(match ch {
        '十' | '拾' => 10,
        '百' | '佰' => 100,
        '千' | '仟' => 1000,
        '万' | '萬' => 10_000,
        _ => return None,
    })
}

fn parse_number(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let (mut total, mut group, mut pending) = (0u32, 0u32, 0u32);
    let mut previous_unit = 10_000;
    for ch in text.chars() {
        if let Some(digit) = digit(ch) {
            pending = pending.checked_mul(10)?.checked_add(digit)?;
        } else {
            let unit = unit(ch)?;
            if unit == 10_000 && total == 0 {
                total = group.checked_add(pending)?.max(1).checked_mul(unit)?;
                group = 0;
                previous_unit = unit;
            } else if unit < previous_unit {
                group = group.checked_add(pending.max(1).checked_mul(unit)?)?;
                previous_unit = unit;
            } else {
                return None;
            }
            pending = 0;
        }
    }
    total.checked_add(group)?.checked_add(pending)
}

fn western_number(text: &str) -> Option<(u32, &str)> {
    static ROMAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^M{0,3}(CM|CD|D?C{0,3})(XC|XL|L?X{0,3})(IX|IV|V?I{0,3})$").unwrap()
    });
    if text.starts_with(is_decimal) {
        let end = text.find(|ch| !is_decimal(ch)).unwrap_or(text.len());
        return Some((parse_number(&text[..end])?, &text[end..]));
    }
    let end = text
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let word = text[..end].to_ascii_uppercase();
    let suffix = &text[end..];
    const WORDS: &str = "ZERO ONE TWO THREE FOUR FIVE SIX SEVEN EIGHT NINE TEN ELEVEN TWELVE \
        THIRTEEN FOURTEEN FIFTEEN SIXTEEN SEVENTEEN EIGHTEEN NINETEEN";
    if let Some(index) = WORDS.split_ascii_whitespace().position(|name| name == word) {
        return Some((index as u32, suffix));
    }
    let tens = [
        "TWENTY", "THIRTY", "FORTY", "FIFTY", "SIXTY", "SEVENTY", "EIGHTY", "NINETY",
    ];
    if let Some(index) = tens.iter().position(|&name| name == word) {
        let value = (index as u32 + 2) * 10;
        if let Some(tail) = suffix.strip_prefix('-') {
            let end = tail
                .find(|ch: char| !ch.is_ascii_alphabetic())
                .unwrap_or(tail.len());
            if let Some(one) = WORDS
                .split_ascii_whitespace()
                .take(10)
                .skip(1)
                .position(|name| name.eq_ignore_ascii_case(&tail[..end]))
            {
                return Some((value + one as u32 + 1, &tail[end..]));
            }
        }
        return Some((value, suffix));
    }
    if word.is_empty() || !ROMAN.is_match(&word) {
        return None;
    }
    let (mut value, mut last) = (0, 0);
    for ch in word.bytes().rev() {
        let current = match ch {
            b'I' => 1,
            b'V' => 5,
            b'X' => 10,
            b'L' => 50,
            b'C' => 100,
            b'D' => 500,
            _ => 1000,
        };
        if current < last {
            value -= current;
        } else {
            value += current;
            last = current;
        }
    }
    Some((value, suffix))
}

fn gap<'a>(text: &'a str, left: &Heading<'_>, right: &Heading<'_>) -> &'a str {
    trim_line(&text[left.end..right.start])
}

fn contents_marker(label: &str) -> bool {
    matches!(label, "目录" | "目錄" | "目 录" | "目次")
        || [
            "Contents",
            "Table of Contents",
            "Table des matières",
            "Inhaltsverzeichnis",
            "Indice",
        ]
        .iter()
        .any(|word| word.eq_ignore_ascii_case(label))
}

fn page_reference(label: &str) -> Option<regex::Match<'_>> {
    static PAGE_LEADER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:[.．…⋯·]{2,}|\t)[ \t]*[0-9０-９]+\s*$").unwrap());
    PAGE_LEADER.find(label)
}

fn contents_title(label: &str) -> &str {
    page_reference(label).map_or(label, |leader| label[..leader.start()].trim_end())
}

fn body_marker(label: &str) -> bool {
    matches!(label, "正文" | "本文") || label.eq_ignore_ascii_case("main text")
}

fn chapter_with_volumes(headings: &[Heading<'_>], first: usize, chapter: usize) -> usize {
    headings[first..chapter]
        .iter()
        .rposition(|heading| heading.level() != Some(Level::Volume))
        .map_or(first, |index| first + index + 1)
}

fn marked_contents(text: &str, start: usize, headings: &[Heading<'_>]) -> Range<usize> {
    let first = headings.partition_point(|heading| heading.start < start);
    let mut end = first;
    let mut last_heading = None;
    let mut body_follows = false;
    for (offset, line) in lines(&text[start..]) {
        let (label, marked) = heading_label(line);
        if label.is_empty() {
            continue;
        }
        if contents_marker(label) || body_marker(label) {
            break;
        }
        let reference = page_reference(label);
        if headings
            .get(end)
            .is_some_and(|heading| heading.start == start + offset)
        {
            last_heading = Some((reference, marked));
            end += 1;
        } else if reference.is_some() {
            last_heading = None;
        } else {
            body_follows = true;
            break;
        }
    }

    // The last heading before prose can be the first body chapter, including after a volume label.
    if body_follows && let Some((reference, marked)) = last_heading {
        let last = &headings[end - 1];
        let tabbed_restart = reference.is_some_and(|leader| leader.as_str().starts_with('\t'))
            && last.number.is_some()
            && headings[first..end - 1]
                .iter()
                .any(|entry| entry.number == last.number);
        let restarts_here = tabbed_restart
            || headings[first..end - 1]
                .iter()
                .any(|entry| contents_title(entry.label) == last.label);
        // A contents note can precede the actual restart instead of following a body heading.
        let restarts_after_note = headings.get(end).is_some_and(|next| {
            next.number
                .zip(last.number)
                .is_some_and(|(next, last)| next.level == last.level && next.value <= last.value)
                && headings[first..end]
                    .iter()
                    .any(|entry| contents_title(entry.label) == next.label)
        });
        if (reference.is_none() || marked || tabbed_restart)
            && (restarts_here || !restarts_after_note)
        {
            end = chapter_with_volumes(headings, first, end - 1);
        }
    }
    first..end
}

fn unmarked_contents(text: &str, headings: &[Heading<'_>]) -> usize {
    let run = 1 + headings
        .windows(2)
        .take_while(|pair| {
            lines(gap(text, &pair[0], &pair[1])).all(|(_, line)| {
                let (label, _) = heading_label(line);
                label.is_empty() || page_reference(label).is_some()
            })
        })
        .count();
    if run < 2 || run == headings.len() {
        return 0;
    }
    let after_list = gap(text, &headings[run - 1], &headings[run]);
    let has_divider = lines(after_list)
        .next()
        .is_some_and(|(_, line)| body_marker(heading_label(line).0));
    let cutoff = if has_divider {
        run
    } else {
        chapter_with_volumes(headings, 0, run - 1)
    };
    let body_labels: HashSet<_> = headings[cutoff..]
        .iter()
        .map(|heading| heading.label)
        .collect();
    let repeats = headings[..cutoff]
        .iter()
        .filter(|entry| {
            entry.level() != Some(Level::Volume)
                && body_labels.contains(contents_title(entry.label))
        })
        .take(2)
        .count();
    if repeats == 2 { cutoff } else { 0 }
}

fn skip_contents(text: &str, headings: &mut Vec<Heading<'_>>) {
    if headings.is_empty() {
        return;
    }
    let mut skip = vec![false; headings.len()];
    for (offset, line) in lines(text) {
        if contents_marker(heading_label(line).0) {
            skip[marked_contents(text, offset + line.len(), headings)].fill(true);
        }
    }
    if !skip.contains(&true) {
        skip[..unmarked_contents(text, headings)].fill(true);
    }
    let mut skip = skip.into_iter();
    headings.retain(|_| skip.next() == Some(false));
}

fn support_numbered(text: &str, headings: &[Heading<'_>], level: Level, accepted: &mut [bool]) {
    let indices: Vec<_> = headings
        .iter()
        .enumerate()
        .filter_map(|(index, heading)| (heading.level() == Some(level)).then_some(index))
        .collect();
    for (position, &index) in indices.iter().enumerate() {
        if accepted[index] {
            continue;
        }
        let current = &headings[index];
        let before = position.checked_sub(1).map(|at| &headings[indices[at]]);
        let after = indices.get(position + 1).map(|&at| &headings[at]);
        if [before, after]
            .into_iter()
            .flatten()
            .any(|neighbor| neighbor.number == current.number)
        {
            continue;
        }
        accepted[index] = before
            .is_some_and(|prev| current.follows(prev, 3) && !gap(text, prev, current).is_empty())
            || after.is_some_and(|next| {
                next.follows(current, 3) && !gap(text, current, next).is_empty()
            });
    }
}

fn select_levels(text: &str, headings: &[Heading<'_>], accepted: &mut [bool]) {
    let volumes: Vec<_> = headings
        .iter()
        .zip(accepted.iter())
        .enumerate()
        .filter_map(|(index, (heading, &accept))| {
            (index != 0 && accept && heading.level() == Some(Level::Volume)).then_some(index)
        })
        .collect();
    let mut start = 0;
    for end in volumes.into_iter().chain(std::iter::once(headings.len())) {
        let headings = &headings[start..end];
        let accepted = &mut accepted[start..end];
        if !headings
            .iter()
            .zip(accepted.iter())
            .any(|(heading, &accept)| {
                accept && matches!(heading.level(), Some(Level::Chapter | Level::Section))
            })
        {
            // An isolated attached title is a fallback, so it cannot override a clear section list.
            for (heading, accept) in headings.iter().zip(accepted.iter_mut()) {
                *accept |= heading.evidence == Evidence::Layout;
            }
        }
        let first_chapter = headings
            .iter()
            .zip(accepted.iter())
            .position(|(heading, &accept)| accept && heading.level() == Some(Level::Chapter));
        let has_numbered = headings
            .iter()
            .zip(accepted.iter())
            .any(|(heading, &accept)| {
                accept && matches!(heading.level(), Some(Level::Chapter | Level::Section))
            });
        if !has_numbered {
            support_outlines(text, headings, accepted);
        }
        for (index, (heading, accept)) in headings.iter().zip(accepted).enumerate() {
            match heading.level() {
                Some(Level::Outline) if has_numbered => *accept = false,
                Some(Level::Section) if first_chapter.is_some_and(|first| index > first) => {
                    *accept = false;
                }
                _ => {}
            }
        }
        start = end;
    }
}

fn support_outlines(text: &str, headings: &[Heading<'_>], accepted: &mut [bool]) {
    let indices: Vec<_> = headings
        .iter()
        .enumerate()
        .filter_map(|(index, heading)| (heading.level() == Some(Level::Outline)).then_some(index))
        .collect();
    let mut start = 0;
    for end in 1..=indices.len() {
        if end < indices.len() {
            let (left, right) = (&headings[indices[end - 1]], &headings[indices[end]]);
            let body = gap(text, left, right);
            if right.follows(left, 1)
                && (body.chars().take(24).count() == 24
                    || body.contains(['。', '！', '？', '.', '!', '?']))
            {
                continue;
            }
        }
        // Bare numbers also appear in page numbers and enumerated lists.
        if end - start >= 3 {
            for &index in &indices[start..end] {
                accepted[index] = true;
            }
        }
        start = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check<'a>(text: &'a str, titles: &[&str]) -> Vec<&'a str> {
        let chapters = detect(text, ChapterTitles::default());
        assert_eq!(
            chapters
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            titles
        );
        let mut end = 0;
        let sections = chapters
            .into_iter()
            .map(|(_, range)| {
                assert_eq!(range.start, end);
                end = range.end;
                &text[range]
            })
            .collect();
        assert_eq!(end, text.len());
        sections
    }

    #[test]
    fn keeps_prose_and_subheadings_in_their_chapter() {
        let text = concat!(
            "第五章 校园\n　　风吹过教室。\n",
            "第一节课马上开始，穿校服的学生跑进教学楼。\n",
            "第二回合开始了。\n",
            "第一节 值日\n　　小林走向操场。\n",
            "第六章开头的故事当时还无人知晓。\n",
            "第六章 教室\n门开了。"
        );
        let sections = check(text, &["第五章 校园", "第六章 教室"]);
        assert!(sections[0].contains("第一节课马上开始"));
        assert!(sections[0].ends_with("第六章开头的故事当时还无人知晓。\n"));
    }

    #[test]
    fn attached_prose_cannot_replace_a_clear_section_list() {
        let text = concat!(
            "第一节 起航\n她终于找到了地图。\n\n",
            "第一章以后还会看到更多\n\n她放下手稿。\n\n",
            "第二节 风暴\n船剧烈摇晃。",
        );
        let sections = check(text, &["第一节 起航", "第二节 风暴"]);
        assert!(sections[0].contains("第一章以后还会看到更多"));

        check(
            "第一节 回忆\n她想起从前的事。\n\n第二节 启程\n太阳快出来了。\n\n第一章 远山\n他们在山下停了下来。",
            &["第一节 回忆", "第二节 启程", "第一章 远山"],
        );
    }

    #[test]
    fn recognizes_wrapped_headings_and_preserves_line_endings_and_bom() {
        let text = concat!(
            "\u{feff}　\r\n【第０１章：起程】\r\n　　天亮了。\r\n",
            "**第貳章　歸船**\r河水涨了。\r",
            "### 第三章　無風 ##\n午后无风。"
        );
        let sections = check(text, &["第０１章：起程", "第貳章　歸船", "第三章　無風"]);
        assert!(sections[0].starts_with("\u{feff}　\r\n"));
        assert_eq!(sections[1], "**第貳章　歸船**\r河水涨了。\r");
    }

    #[test]
    fn recognizes_numbering_without_spaces_and_allows_missing_numbers() {
        let text = "開場。\n第十二話出発\n她离开了家。\n第十四話峠道\n队伍开始上山。\n第十五話山頂\n夕阳落了。";
        check(
            text,
            &["前言", "第十二話出発", "第十四話峠道", "第十五話山頂"],
        );
    }

    #[test]
    fn supports_localized_markers_and_special_chapters() {
        let text = concat!(
            "Prologue — Long ago\nWe stayed ashore.\n",
            "CHAPTER IV — Drift\nThe boat left in the morning.\n",
            "Chapter Five: Harbor\nWe reached the bay.\n",
            "Chapitre ６ : Retour\nLa mer était calme.\n",
            "Kapitel 7: Heimkehr\nDas Boot kehrte zurück.\n",
            "Capitolo VIII – Sera\nLa barca tornò.\n",
            "Épilogue : Salut\nEnfin."
        );
        check(
            text,
            &[
                "Prologue — Long ago",
                "CHAPTER IV — Drift",
                "Chapter Five: Harbor",
                "Chapitre ６ : Retour",
                "Kapitel 7: Heimkehr",
                "Capitolo VIII – Sera",
                "Épilogue : Salut",
            ],
        );
        check(
            "楔子：雾\n雾从山下升起。\n第一章 出发\n她提起了伞。\n番外一 新年\n雪停了。\n尾聲（下）\n灯又亮了。",
            &["楔子：雾", "第一章 出发", "番外一 新年", "尾聲（下）"],
        );
    }

    #[test]
    fn keeps_long_titles_with_numbering_evidence_and_marked_titles_with_prepositions() {
        let long_title =
            "第二章 原来，那个从小到大一直被我当成秘密的故事，早在我出生之前就已经发生过了！";
        let text = format!(
            "第一章 入夜\n　　雨声越来越大。\n\n{long_title}\n　　我终于见到了那个人。\n\n第三章 旅人\n　　他从南方来。"
        );
        check(&text, &["第一章 入夜", long_title, "第三章 旅人"]);

        check(
            "## Chapter 1 — Departure\nThe boat waited.\n\n## Chapter 2 in which we cross the inlet\nWe got wet.\n\n## Chapter 3 — Arrival\nThe town was still asleep.",
            &[
                "Chapter 1 — Departure",
                "Chapter 2 in which we cross the inlet",
                "Chapter 3 — Arrival",
            ],
        );
    }

    #[test]
    fn contents_and_volume_titles_do_not_add_duplicate_chapters() {
        let text = concat!(
            "目 录\r\n第一章 起程\r\n第二章 归船\r\n第三章 暮色 …… 62\r\n",
            "\r\n第一卷　河流\r\n第一章 起程\r\n天亮了。\r\n",
            "第二章 归船\r\n河水涨了。\r\n",
            "第二卷　归途\r\n第一章 暮色\r\n灯亮了。"
        );
        let sections = check(text, &["前言", "第一章 起程", "第二章 归船", "第一章 暮色"]);
        assert!(sections[0].contains("第三章 暮色 …… 62"));
        assert!(sections[1].starts_with("第一卷　河流\r\n第一章 起程"));
        assert!(sections[3].starts_with("第二卷　归途"));

        check(
            "Chapter I — Start\nChapter II — End\n\nChapter I — Start\nIt rains.\nChapter II — End\nIt stops.",
            &["前言", "Chapter I — Start", "Chapter II — End"],
        );
    }

    #[test]
    fn listed_page_references_do_not_discard_a_volume_with_restarted_numbering() {
        let text = concat!(
            "目录\n第一章 开端 …… 1\n第二章 沿岸 …… 9\n\n",
            "第一卷 离岸\n第一章 开端\n他走向码头。\n\n",
            "第二章 沿岸\n夜里起风了。\n\n",
            "第二卷 返航\n第一章 港口\n他终于回家。",
        );
        let sections = check(text, &["前言", "第一章 开端", "第二章 沿岸", "第一章 港口"]);
        assert!(sections[1].starts_with("第一卷 离岸\n第一章 开端"));
        assert!(sections[1].ends_with("他走向码头。\n\n"));
    }

    #[test]
    fn skips_mixed_contents_entries_after_a_preface() {
        let text = concat!(
            "序言：写在前面\n这是一本关于海洋的书。\n\n",
            "目录\n第一章 起航\n第二章 风暴 …… 9\n第三章 回家\n\n",
            "第一章 起航\n船从码头出发了。\n\n",
            "第二章 风暴\n海浪越来越高。\n\n",
            "第三章 回家\n海面安静下来了。",
        );
        let sections = check(
            text,
            &[
                "序言：写在前面",
                "第一章 起航",
                "第二章 风暴",
                "第三章 回家",
            ],
        );
        assert!(sections[0].contains("第二章 风暴 …… 9"));
        assert_eq!(sections[1], "第一章 起航\n船从码头出发了。\n\n");

        check(
            "目录\n第一章 开端\n第二章 沿岸\t9\n正文\n这份书稿只有连续的正文。",
            &["正文"],
        );
    }

    #[test]
    fn notes_after_contents_do_not_promote_the_last_entry() {
        let text = concat!(
            "目录\n第一章 离岸\n第二章 灯塔\n",
            "全书按航程顺序编排。\n\n",
            "第一章 离岸\n他走向码头。\n\n",
            "第二章 灯塔\n船驶向灯火。"
        );
        let sections = check(text, &["前言", "第一章 离岸", "第二章 灯塔"]);
        assert!(sections[0].ends_with("全书按航程顺序编排。\n\n"));
        assert_eq!(sections[1], "第一章 离岸\n他走向码头。\n\n");
    }

    #[test]
    fn keeps_numeric_titles_after_a_tab() {
        check(
            "第一章 起程\n她坐上去北方的火车。\n\n第二章\t1984\n那年冬天有一场大雪。\n\n第三章 归途\n火车进站了。",
            &["第一章 起程", "第二章\t1984", "第三章 归途"],
        );
        check(
            "目录\n第一章 …… 1\n第二章 …… 5\n\n第一章\t1984\n那年冬天有一场大雪。\n\n第二章\t1990\n火车进站了。",
            &["前言", "第一章\t1984", "第二章\t1990"],
        );
    }

    #[test]
    fn preserves_volume_only_manuscripts_and_inline_volume_headers() {
        check(
            "卷一 山前\n月亮升起来了。\n卷二 海边\n渔火亮了。",
            &["卷一 山前", "卷二 海边"],
        );
        check(
            "第一卷 第四章 出发\n来不及了。\n第五章 洞口\n山洞很深。",
            &["第一卷 第四章 出发", "第五章 洞口"],
        );
    }

    #[test]
    fn chooses_the_chapter_level_within_each_volume() {
        let text = concat!(
            "第一卷 海湾\n第一章 初来\n第一章 初来\n风吹过。\n",
            "第一节 水面\n船荡了起来。\n",
            "第二卷 琴声\n第一节 琴师\n她开始演奏。\n",
            "第二节 线索\n听众看向窗外。"
        );
        let sections = check(text, &["第一章 初来", "第一节 琴师", "第二节 线索"]);
        assert!(sections[0].starts_with("第一卷 海湾\n第一章 初来\n第一章 初来\n"));
        assert!(sections[0].contains("第一节 水面"));
        assert!(sections[1].starts_with("第二卷 琴声"));
    }

    #[test]
    fn recognizes_outline_chapters_inside_volumes() {
        let text = concat!(
            "第一卷 航程\n\n1. 离港\n\n起风了。\n\n",
            "2. 过礁\n\n船慢了下来。\n\n",
            "3. 靠岸\n\n她跳上码头。\n\n",
            "第二卷 归途\n\n## 1. 回家\n\n门口的灯亮着。"
        );
        let sections = check(text, &["1. 离港", "2. 过礁", "3. 靠岸", "1. 回家"]);
        assert!(sections[0].starts_with("第一卷 航程\n\n1. 离港"));
        assert!(sections[3].starts_with("第二卷 归途\n\n## 1. 回家"));
    }

    #[test]
    fn isolated_numbered_sections_need_a_series_with_text_between_them() {
        check(
            "一、前夜\n\n路灯亮着。\n\n二、离家\n\n她披衣出门。\n\n三、归舟\n\n船驶过了码头。",
            &["一、前夜", "二、离家", "三、归舟"],
        );
        check(
            "物品清单\n\n1. 手电筒\n\n2. 水壶\n\n3. 雨伞\n\n一切都收拾好了。",
            &["正文"],
        );
        check(
            "说明\n\n1.25 是本次采用的比例。\n\n2.5 倍是上限。\n\n3.0 表示旧版。",
            &["正文"],
        );
    }

    #[test]
    fn form_feed_page_numbers_do_not_become_chapters() {
        let mut text = String::from("扫描版书稿\n\n");
        for page in 1..=2001 {
            text.push_str(&format!(
                "\u{000c}\n\n{page}\n\n这是一页连续正文，并没有新的章节标题。\n\n"
            ));
        }
        assert_eq!(check(&text, &["正文"]), vec![text.as_str()]);
        check(
            "第一章 雨夜\n晚风吹来。\n\n10\n\n\u{000c}第二章 流水\n河水正在上涨。",
            &["第一章 雨夜", "第二章 流水"],
        );
    }

    #[test]
    fn preserves_plain_text_and_localized_fallback_titles() {
        let text = "第一节课马上开始了。\n\nChapter II of the report describes the harbor.";
        let titles = ChapterTitles {
            preface: "Vorwort",
            body: "Haupttext",
        };
        assert_eq!(
            detect(text, titles),
            vec![("Haupttext".into(), 0..text.len())]
        );

        check(
            "写在前面。\n\n第一回 开场\n旧事重提。",
            &["前言", "第一回 开场"],
        );
    }
}

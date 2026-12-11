import { getLanguage, setLanguage, t, translate, setMessage } from "./i18n.js";

const $ = (selector, scope = document) => scope.querySelector(selector);
const $$ = (selector, scope = document) => Array.from(scope.querySelectorAll(selector));
const SAMPLE = "海风吹过旧书的扉页，一段故事就此开始。";
const settingsTabs = {
  engines: "语音引擎", advanced: "高级语音引擎", text: "文本 API", segmentation: "分段合并", network: "网络"
};
const settingsIcons = { engines: "wave", advanced: "sliders", text: "brackets", segmentation: "split", network: "wifi" };
const iconPaths = {
  wave: "M3 10v4m4.5-7.5v11m4.5-15v19m4.5-15v11m4.5-7.5v4",
  sliders: "M3 6h7m4 0h7M3 12h12m4 0h2M3 18h4m4 0h10m-9-14v4m5 2v4M9 16v4",
  brackets: "M8 5H5v14h3m8-14h3v14h-3m-2-10-4 6",
  split: "M4 6h16M4 11h7m6 0h3M4 18h16m-6-9v4",
  wifi: "M3 9a14 14 0 0 1 18 0M6 12a9 9 0 0 1 12 0m-9 3a4.5 4.5 0 0 1 6 0m-3 3.8h.01",
  upload: "M12 16V4m-4 4 4-4 4 4M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3",
  lens: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 1 0 0-13m5 11 4.5 4.5",
  arrow: "M4 12h15m-6-6 6 6-6 6",
  left: "m15 5-7 7 7 7",
  right: "m9 5 7 7-7 7",
  up: "m5 15 7-7 7 7",
  down: "m5 9 7 7 7-7",
  plus: "M12 5v14M5 12h14",
  check: "m4.5 12 4.6 4.6L19.5 6.5",
  close: "m6 6 12 12M18 6 6 18",
  inherit: "M20 5v6a4 4 0 0 1-4 4H4m0 0 5-5m-5 5 5 5",
  refresh: "M19.5 9A8 8 0 0 0 5.7 6L3 9M3 4v5h5M4.5 15A8 8 0 0 0 18.3 18l2.7-3M21 20v-5h-5",
  link: "m9 8 2.5-2.5a4.2 4.2 0 0 1 6 6L15 14m-6-4-2.5 2.5a4.2 4.2 0 1 0 6 6L15 16m-6.5-.5 7-7",
  book: "M3 5c3.7-.9 6.6-.4 9 2 2.4-2.4 5.3-2.9 9-2v14c-3.6-1-6.5-.4-9 2-2.5-2.4-5.4-3-9-2zM12 7v14",
  headphones: "M3.5 14v-2a8.5 8.5 0 0 1 17 0v2m-17-1.5h3v7h-2c-1 0-1.5-.7-1.5-1.8zm17 0h-3v7h2c1 0 1.5-.7 1.5-1.8z",
  pencil: "m14 5 5 5M5 19l1.5-5L16 4.5a1.7 1.7 0 0 1 2.4 0l1.1 1.1a1.7 1.7 0 0 1 0 2.4L10 17.5z",
  trash: "M4 7h16m-11 0V4h6v3M6 7l1 13h10l1-13m-8 4v5m4-5v5",
  download: "M12 4v12m-4-4 4 4 4-4M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3",
  package: "M4 8l8-4 8 4v9l-8 4-8-4zM4 8l8 4 8-4m-8 4v9M8 6l8 4",
  play: "M9 5.5v13l10-6.5z",
  pause: "M8 5v14m8-14v14",
  stop: "M6 6h12v12H6z",
  file: "M6 3h8l4 4v14H6zM14 3v5h4M9 12h6m-6 4h5",
  sparkle: "M12 2.5l2.4 6.1 6.1 2.4-6.1 2.4-2.4 6.1-2.4-6.1-6.1-2.4 6.1-2.4zM20 17v4m-2-2h4",
};
const state = {
  settings: {}, dataDir: "", engines: [], lastBook: null, lastChapter: {}, recentPreview: null,
  work: null, gen: { documentation: "", requirements: "", draft: null, json: "" },
  engineId: null, textId: null, enableAfterText: false
};
let noticeTimer, workTimer, routeVersion = 0, selectSequence = 0, openSelectMenu;
let settingUpdates = Promise.resolve();

const safe = value => String(value ?? "").replace(/[&<>"']/g, char => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"
})[char]);
const attr = safe;
const pretty = value => JSON.stringify(value, null, 2);
const own = (object, key) => Object.hasOwn(object ?? {}, key);
const messageAttrs = (source, values) => `data-i18n="${attr(source)}"${
  values ? ` data-i18n-params="${attr(JSON.stringify(values))}"` : ""}`;
const message = (source, values) => `<span ${messageAttrs(source, values)}></span>`;
const icon = name => `<svg viewBox="0 0 24 24" class="line-icon" aria-hidden="true"><path d="${iconPaths[name]}"/></svg>`;
const actionLabel = (name, label) => `${icon(name)}${message(label)}`;
const panelHeading = (name, label) => `<h2 class="panel-heading"><span class="section-icon">${icon(name)}</span><span class="truncate" data-i18n>${label}</span></h2>`;

function hideOverflowTooltip() {
  const tooltip = $("#overflow-tooltip");
  if (tooltip.hidePopover && tooltip.matches(":popover-open")) tooltip.hidePopover();
}

function bindOverflowTooltip() {
  const tooltip = $("#overflow-tooltip");
  if (!tooltip.showPopover) return;
  const overflows = label => label?.clientWidth > 0 && label.scrollWidth > label.clientWidth;
  function labelAt(target) {
    const label = target?.closest?.(".truncate");
    if (label) return label;
    const control = target?.closest?.("a, button, [role=option]");
    if (control?.dataset.tooltip) return control;
    return control ? $$(".truncate", control).find(overflows) : null;
  }
  function show(label) {
    const text = label?.dataset.tooltip || (overflows(label) ? label.textContent.trim() : "");
    if (!text || label.closest('[aria-expanded="true"]')) return hideOverflowTooltip();
    tooltip.textContent = text;
    if (!tooltip.matches(":popover-open")) tooltip.showPopover();

    const anchor = label.closest("button, a:not(.book-card), [role=option]") ?? label;
    const { left, right, top, bottom } = anchor.getBoundingClientRect();
    const { clientWidth, clientHeight } = document.documentElement;
    const { offsetWidth: width, offsetHeight: height } = tooltip;
    const gutter = 10, gap = 14, arrowInset = 16;
    const centerX = (left + right) / 2, centerY = (top + bottom) / 2;
    const clamp = (value, min, max) => Math.max(min, Math.min(value, max));
    const fitsRight = right + gap + width <= clientWidth - gutter;
    const fitsLeft = left - gap - width >= gutter;
    let placement, x, y, arrow;
    if (fitsRight || fitsLeft) {
      placement = fitsRight ? "right" : "left";
      x = fitsRight ? right + gap : left - gap - width;
      y = clamp(centerY - height / 2, gutter, clientHeight - height - gutter);
      arrow = clamp(centerY - y, arrowInset, height - arrowInset);
    } else {
      const above = top - gap - gutter, below = clientHeight - bottom - gap - gutter;
      const placeBelow = below >= height || below >= above;
      placement = placeBelow ? "bottom" : "top";
      x = clamp(centerX - width / 2, gutter, clientWidth - width - gutter);
      y = clamp(placeBelow ? bottom + gap : top - gap - height, gutter, clientHeight - height - gutter);
      arrow = clamp(centerX - x, arrowInset, width - arrowInset);
    }
    tooltip.dataset.placement = placement;
    tooltip.style.left = `${x}px`;
    tooltip.style.top = `${y}px`;
    tooltip.style.setProperty("--tooltip-arrow", `${arrow}px`);
  }
  document.addEventListener("pointerover", event => {
    if (event.pointerType !== "touch") show(labelAt(event.target));
  });
  document.addEventListener("pointerout", event => {
    if (labelAt(event.target) !== labelAt(event.relatedTarget)) hideOverflowTooltip();
  });
  document.addEventListener("focusin", event => {
    if (event.target.matches(":focus-visible")) show(labelAt(event.target));
  });
  document.addEventListener("focusout", hideOverflowTooltip);
  document.addEventListener("click", hideOverflowTooltip, true);
  document.addEventListener("keydown", event => { if (event.key === "Escape") hideOverflowTooltip(); });
}

class MessageError extends Error {
  constructor(source, values) {
    super(source);
    this.values = values;
  }
}

const errorMessage = error => error instanceof MessageError
  ? [error.message, error.values] : ["{error}", { error: error?.message ?? String(error ?? "") }];
const setError = (element, error) => setMessage(element, ...errorMessage(error));
const errorAttrs = error => messageAttrs(...errorMessage(error));

const player = (element, id) => {
  element.src = `/api/audio/${id}`;
  element.closest(".wave-player").hidden = false;
};

const waveMarks = 72;

function wavePath(levels = []) {
  const peak = Math.max(.04, ...levels);
  return Array.from({ length: waveMarks }, (_, index) => {
    const v = 2.5 + 31 * Math.sqrt((levels[index] ?? 0) / peak);
    return `M${(2 + 236 * index / (waveMarks - 1)).toFixed(2)} ${(21 - v / 2).toFixed(2)}v${v.toFixed(2)}`;
  }).join(" ");
}

const emptyWave = wavePath();

function wavePlayer(id, audioId = null) {
  return `<div class="wave-player" ${audioId ? "" : "hidden"}>
    <button type="button" class="wave-toggle icon-button" data-playing="false" data-i18n-aria-label="播放">${icon("play")}</button>
    <div class="wave-controls"><div class="wave-timeline">
      <svg class="waveform" viewBox="0 0 240 42" preserveAspectRatio="none" aria-hidden="true">
        <defs><linearGradient id="${id}-timeline">
          <stop offset="0" class="wave-past"/><stop offset="0" class="wave-past"/>
          <stop offset="0" class="wave-ahead"/><stop offset="1" class="wave-ahead"/>
        </linearGradient></defs>
        <path d="${emptyWave}" stroke="url(#${id}-timeline)" vector-effect="non-scaling-stroke"/>
      </svg>
      <input type="range" class="wave-seek" min="0" max="1000" step="1" value="0" disabled data-i18n-aria-label="播放进度">
    </div><span class="wave-time mono" aria-hidden="true">00:00 / 00:00</span></div>
    <audio id="${id}" preload="metadata" ${audioId ? `src="/api/audio/${attr(audioId)}"` : ""} hidden></audio>
    <p class="wave-error error" role="status" hidden data-i18n>无法播放音频。</p>
  </div>`;
}

function bindWavePlayer(panel) {
  const audio = $("audio", panel);
  const button = $(".wave-toggle", panel);
  const seek = $(".wave-seek", panel);
  const path = $(".waveform path", panel);
  const stops = $$(".waveform stop", panel);
  const output = $(".wave-time", panel);
  const error = $(".wave-error", panel);
  let lookup;
  const formatTime = value => {
    const seconds = Number.isFinite(value) ? Math.floor(value) : 0;
    return [Math.floor(seconds / 60), seconds % 60].map(number => String(number).padStart(2, "0")).join(":");
  };
  function updateTime() {
    const duration = audio.duration;
    const ready = Number.isFinite(duration) && duration > 0;
    const fraction = ready ? audio.currentTime / duration : 0;
    seek.disabled = !ready;
    seek.value = Math.round(fraction * 1000);
    const time = `${formatTime(audio.currentTime)} / ${formatTime(duration)}`;
    output.textContent = time;
    seek.setAttribute("aria-valuetext", time);
    stops[1].setAttribute("offset", fraction);
    stops[2].setAttribute("offset", fraction);
  }
  function updateToggle() {
    const playing = !audio.paused && !audio.ended;
    const label = playing ? "暂停" : "播放";
    button.dataset.playing = playing;
    button.innerHTML = icon(playing ? "pause" : "play");
    button.dataset.i18nAriaLabel = label;
    button.setAttribute("aria-label", t(label));
  }
  function resetWave() {
    lookup?.abort();
    lookup = undefined;
    path.setAttribute("d", emptyWave);
  }
  async function readWave() {
    if (!panel.isConnected) return;
    updateTime();
    resetWave();
    if (!(audio.duration > 0 && audio.duration <= 180)) return;
    const request = new AbortController();
    const source = audio.currentSrc;
    lookup = request;
    const maxBytes = 4 * 1024 * 1024;
    try {
      const response = await fetch(source, { headers: { Range: `bytes=0-${maxBytes - 1}` }, signal: request.signal });
      const size = Number(response.headers.get("content-range")?.split("/").at(-1) ?? response.headers.get("content-length"));
      if (!response.ok || !(size > 0 && size <= maxBytes) || !panel.isConnected) {
        await response.body?.cancel();
        return;
      }
      const bytes = await response.arrayBuffer();
      const buffer = await new OfflineAudioContext(1, 1, 12000).decodeAudioData(bytes);
      if (request.signal.aborted || audio.currentSrc !== source || !panel.isConnected) return;
      const samples = buffer.getChannelData(0);
      const levels = Array.from({ length: waveMarks }, (_, index) => {
        const start = Math.floor(samples.length * index / waveMarks);
        const end = Math.floor(samples.length * (index + 1) / waveMarks);
        let peak = 0;
        for (let i = start; i < end; i++) peak = Math.max(peak, Math.abs(samples[i]));
        return peak;
      });
      path.setAttribute("d", wavePath(levels));
    } catch { /* The time scale is available even when the browser cannot decode a waveform. */ }
  }
  on(button, () => audio.paused ? audio.play() : audio.pause());
  on(seek, () => { audio.currentTime = audio.duration * Number(seek.value) / 1000; }, "input");
  audio.addEventListener("loadedmetadata", readWave);
  audio.addEventListener("emptied", () => { resetWave(); updateTime(); updateToggle(); });
  audio.addEventListener("error", () => {
    button.disabled = true;
    error.hidden = false;
    updateTime();
    updateToggle();
  });
  audio.addEventListener("loadstart", () => { button.disabled = false; error.hidden = true; });
  for (const event of ["timeupdate", "durationchange"]) audio.addEventListener(event, updateTime);
  for (const event of ["play", "pause", "ended"]) audio.addEventListener(event, updateToggle);
  if (audio.readyState >= HTMLMediaElement.HAVE_METADATA) void readWave();
}

function parts() {
  const [screen, section, chapter] = (location.hash.slice(1) || "library").split("/");
  if (screen === "settings") return [screen, own(settingsTabs, section) ? section : "engines"];
  if (screen === "generator") return ["settings", "advanced"];
  if (own(settingsTabs, screen)) return ["settings", screen];
  return [screen, section, chapter];
}

const setPage = html => {
  hideOverflowTooltip();
  openSelectMenu?.close();
  const page = $("#page");
  for (const audio of $$("audio[src]", page)) {
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
  }
  page.innerHTML = html;
  translate(page);
  enhanceSelects(page);
  for (const panel of $$(".wave-player", page)) bindWavePlayer(panel);
};

function setSettingsPage(section, html) {
  const hadTabFocus = document.activeElement?.closest(".settings-tabs");
  setPage(`<header class="page-heading"><h1 data-i18n>设置</h1></header>
    <div class="settings-layout">
      <nav class="settings-tabs" data-i18n-aria-label="设置分类">
        ${Object.entries(settingsTabs).map(([id, label]) => `<a href="#settings/${id}"
          ${id === section ? 'aria-current="page"' : ""}>${icon(settingsIcons[id])}<span class="truncate" data-i18n>${label}</span></a>`).join("")}
      </nav>
      <div class="settings-content">${html}</div>
    </div>`);
  if (hadTabFocus) $(".settings-tabs a[aria-current=page]").focus({ preventScroll: true });
}

function toast(text, error = false, values) {
  const notice = $("#notice");
  setMessage(notice, text, values);
  notice.dataset.error = error;
  notice.hidden = false;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => { notice.hidden = true; }, error ? 8500 : 3500);
}

function toastError(error) {
  const [source, values] = errorMessage(error);
  toast(source, true, values);
}

async function api(url, method = "GET", payload) {
  const init = { method };
  if (payload !== undefined) {
    init.headers = { "Content-Type": "application/json" };
    init.body = JSON.stringify(payload);
  }
  const response = await fetch(url, init);
  if (response.status === 204) return null;
  const json = response.headers.get("content-type")?.includes("application/json");
  const result = json ? await response.json() : await response.text();
  if (!response.ok) {
    const detail = json ? result?.error : result;
    if (detail) {
      const error = new Error(detail);
      if (json && result.code) error.code = result.code;
      throw error;
    }
    throw new MessageError("请求失败（{status}）", { status: response.status });
  }
  return result;
}

function on(element, callback, event = "click") {
  if (!element) return;
  element.addEventListener(event, async e => {
    try { await callback(e); }
    catch (error) { toastError(error); }
  });
}

function click(selector, callback, scope = document) {
  on($(selector, scope), async e => {
    const button = e.currentTarget;
    button.disabled = true;
    try { await callback(e); }
    finally { button.disabled = false; }
  });
}

function enhanceSelects(scope) {
  if (!HTMLElement.prototype.showPopover) return;
  for (const select of $$("label > select:not([multiple])", scope)) {
    const id = select.id || `select-${++selectSequence}`;
    const label = select.parentElement;
    const field = document.createElement("div");
    const trigger = document.createElement("button");
    const value = document.createElement("span");
    const menu = document.createElement("div");
    const listId = `${id}-listbox`;
    field.className = "select-field";
    if (label.dataset.optional !== undefined) {
      field.dataset.optional = label.dataset.optional;
      delete label.dataset.optional;
    }
    trigger.type = "button";
    trigger.className = "select-trigger";
    value.className = "truncate";
    trigger.id = `${id}-trigger`;
    trigger.disabled = select.disabled;
    trigger.append(value);
    trigger.setAttribute("role", "combobox");
    trigger.setAttribute("aria-controls", listId);
    trigger.setAttribute("aria-expanded", "false");
    if (select.required) trigger.setAttribute("aria-required", "true");
    // Keep the native field for validation, form data and existing change handlers.
    select.tabIndex = -1;
    select.setAttribute("aria-hidden", "true");
    label.htmlFor = trigger.id;
    menu.id = listId;
    menu.className = "select-menu";
    menu.setAttribute("role", "listbox");
    label.id = `${id}-caption`;
    menu.setAttribute("aria-labelledby", label.id);
    menu.setAttribute("popover", "auto");
    trigger.popoverTargetElement = menu;
    label.before(field);
    field.append(label, select, trigger, menu);

    const rows = Array.from(select.options).filter(option => !option.hidden).map(option => {
      const row = document.createElement("div");
      const text = document.createElement("span");
      text.className = "truncate";
      row.id = `${listId}-${option.index}`;
      row.setAttribute("role", "option");
      row.append(text);
      if (option.disabled) row.setAttribute("aria-disabled", "true");
      menu.append(row);
      return { option, row, text };
    });
    const choices = rows.filter(({ option }) => !option.disabled);
    let empty;
    if (!rows.length) {
      empty = document.createElement("div");
      empty.className = "select-empty";
      empty.setAttribute("role", "option");
      empty.setAttribute("aria-selected", "false");
      empty.setAttribute("aria-disabled", "true");
      menu.append(empty);
    }

    let highlighted = -1;
    let search = "", searchedAt = 0;
    const isOpen = () => menu.matches(":popover-open");
    function sync() {
      const selected = select.selectedOptions[0];
      value.textContent = selected?.label ?? "";
      if (selected?.lang) value.lang = selected.lang;
      else value.removeAttribute("lang");
      trigger.classList.toggle("placeholder", !selected || selected.hidden);
      if (select.validity.valid) trigger.removeAttribute("aria-invalid");
      for (const { option, row, text } of rows) {
        text.textContent = option.label;
        if (option.lang) row.lang = option.lang;
        row.setAttribute("aria-selected", String(option.selected));
      }
      if (empty) empty.textContent = t(select.dataset.emptyText || "暂无选项");
    }
    function close() { if (isOpen()) menu.hidePopover(); }
    function place() {
      const { top, bottom, left, width } = trigger.getBoundingClientRect();
      const viewport = document.documentElement;
      if (!width) return close();
      let visibleTop = Math.max(0, top);
      let visibleBottom = Math.min(viewport.clientHeight, bottom);
      for (let ancestor = trigger.parentElement; ancestor && ancestor !== viewport; ancestor = ancestor.parentElement) {
        if (getComputedStyle(ancestor).overflowY === "visible") continue;
        const clipTop = ancestor.getBoundingClientRect().top + ancestor.clientTop;
        visibleTop = Math.max(visibleTop, clipTop);
        visibleBottom = Math.min(visibleBottom, clipTop + ancestor.clientHeight);
      }
      if (visibleBottom <= visibleTop) return close();
      const gutter = 8, gap = 7;
      const below = viewport.clientHeight - visibleBottom - gap - gutter;
      const above = visibleTop - gap - gutter;
      const menuWidth = Math.min(Math.max(width, Number(select.dataset.menuWidth) || 0), viewport.clientWidth - 2 * gutter);
      menu.style.width = `${menuWidth}px`;
      menu.style.left = `${Math.max(gutter, Math.min(left, viewport.clientWidth - menuWidth - gutter))}px`;
      const naturalHeight = Math.min(menu.scrollHeight + 2, 274);
      const flip = below < naturalHeight && above > below;
      const height = Math.min(naturalHeight, Math.max(0, flip ? above : below));
      menu.style.maxHeight = `${height}px`;
      menu.style.top = `${flip ? visibleTop - gap - height : visibleBottom + gap}px`;
    }
    function highlight(index) {
      if (!isOpen() || !choices.length) return;
      choices[highlighted]?.row.removeAttribute("data-active");
      highlighted = Math.max(0, Math.min(choices.length - 1, index));
      const row = choices[highlighted].row;
      row.setAttribute("data-active", "");
      trigger.setAttribute("aria-activedescendant", row.id);
      row.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
    function show(fromEnd = false) {
      if (select.disabled) return;
      openSelectMenu?.close();
      menu.showPopover();
      openSelectMenu = { close, place };
      place();
      const selected = choices.findIndex(({ option }) => option.selected);
      highlight(selected >= 0 ? selected : fromEnd ? choices.length - 1 : 0);
    }
    function choose(option) {
      close();
      trigger.focus({ preventScroll: true });
      if (!option || select.disabled || select.selectedIndex === option.index) return;
      select.selectedIndex = option.index;
      select.dispatchEvent(new Event("input", { bubbles: true }));
      select.dispatchEvent(new Event("change", { bubbles: true }));
    }
    menu.addEventListener("beforetoggle", event => {
      hideOverflowTooltip();
      const opened = event.newState === "open";
      trigger.setAttribute("aria-expanded", String(opened));
      if (opened) return;
      trigger.removeAttribute("aria-activedescendant");
      choices[highlighted]?.row.removeAttribute("data-active");
      highlighted = -1;
      search = "";
      openSelectMenu = null;
    });
    for (const { option, row } of choices) row.addEventListener("click", () => choose(option));
    trigger.addEventListener("click", event => {
      event.preventDefault();
      if (isOpen()) close();
      else show();
    });
    trigger.addEventListener("keydown", event => {
      if (select.disabled) return;
      switch (event.key) {
        case "ArrowDown":
        case "ArrowUp":
          if (isOpen()) highlight(highlighted + (event.key === "ArrowDown" ? 1 : -1));
          else show(event.key === "ArrowUp");
          break;
        case "Home":
        case "End":
          if (!isOpen()) show();
          highlight(event.key === "Home" ? 0 : choices.length - 1);
          break;
        case "Enter":
        case " ":
          if (!isOpen()) return;
          choose(choices[highlighted]?.option);
          break;
        case "Escape":
          if (!isOpen()) return;
          event.stopPropagation();
          close();
          break;
        case "Tab": close(); return;
        default: {
          if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey) return;
          if (!isOpen()) show();
          const now = Date.now();
          search = (now - searchedAt < 600 ? search : "") + event.key.toLocaleLowerCase();
          searchedAt = now;
          const match = choices.findIndex(({ option }) => option.label.toLocaleLowerCase().startsWith(search));
          if (match >= 0) highlight(match);
        }
      }
      event.preventDefault();
    });
    select.addEventListener("input", sync);
    select.addEventListener("change", sync);
    select.addEventListener("localechange", sync);
    select.addEventListener("invalid", () => {
      trigger.setAttribute("aria-invalid", "true");
      requestAnimationFrame(() => trigger.focus({ preventScroll: true }));
    });
    sync();
  }
}

function repositionMenus() {
  hideOverflowTooltip();
  openSelectMenu?.place();
}

window.addEventListener("resize", repositionMenus);
document.addEventListener("scroll", repositionMenus, { capture: true, passive: true });

function go(where) {
  if (location.hash === `#${where}`) void route();
  else location.hash = where;
}

function theme() {
  const value = state.settings.theme ?? "system";
  document.documentElement.dataset.theme = value;
  const dark = value === "dark" || (value === "system" && darkPreference.matches);
  $('meta[name="theme-color"]').content = dark ? "#243942" : "#d6e9ea";
  const button = $("#theme");
  const names = { light: "浅色", dark: "深色", system: "跟随系统" };
  const description = `${t(names[value])} · ${t("切换主题")}`;
  button.dataset.tooltip = description;
  button.setAttribute("aria-label", description);
  const path = value === "dark"
    ? '<path d="M20 15.2A8.5 8.5 0 0 1 8.8 4 8.5 8.5 0 1 0 20 15.2Z"/>'
    : value === "light" ? '<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5"/>'
      : '<rect x="3" y="4.5" width="18" height="13" rx="2"/><path d="M8 21h8m-4-3.5V21"/>';
  button.innerHTML = `<svg viewBox="0 0 24 24" class="line-icon" aria-hidden="true">${path}</svg>`;
}

const darkPreference = matchMedia("(prefers-color-scheme: dark)");
darkPreference.addEventListener("change", theme);

function settings(patch) {
  const update = settingUpdates.then(async () => {
    state.settings = await api("/api/settings", "PATCH", patch);
    theme();
  });
  settingUpdates = update.catch(() => {});
  return update;
}

async function reloadSettings() {
  const result = await api("/api/settings");
  state.settings = result.preferences;
  state.dataDir = result.data_dir;
  theme();
}

async function route() {
  const version = ++routeVersion;
  const active = () => version === routeVersion;
  const [screen, section, chapter] = parts();
  state.work = null;
  if (screen !== "settings" || section !== "text") state.enableAfterText = false;
  for (const nav of $$(".primary-navigation a")) {
    const selected = nav.dataset.nav === screen;
    if (selected) nav.setAttribute("aria-current", "page");
    else nav.removeAttribute("aria-current");
  }
  try {
    switch (screen) {
      case "studio": await showStudio(section, chapter, active); break;
      case "settings":
        await { engines: showEngines, advanced: showGenerator, text: showText,
          segmentation: showSegmentation, network: showNetwork }[section](active);
        break;
      default: await showLibrary(active);
    }
  } catch (error) {
    if (active()) {
      setPage(`<section class="panel empty"><h1 data-i18n>页面无法加载</h1><p class="error" ${errorAttrs(error)}></p>
        <a class="button action-button" href="#library">${actionLabel("book", "返回书库")}</a></section>`);
    }
  }
}

async function listBooks() {
  const books = await api("/api/books");
  const designs = ["herb", "city", "valley", "tide"];
  return books.map((book, index) => ({ ...book, cover: designs[(books.length - index - 1) % designs.length] }));
}

function cover(book, design = book.cover ?? "tide") {
  return `<div class="cover cover-${design}" aria-hidden="true">
    <svg viewBox="0 0 240 312"><use href="/book-covers.svg#art-cover-${design}"/></svg><span>${safe(book.title)}</span></div>`;
}

async function showLibrary(active) {
  const books = await listBooks();
  if (!active()) return;
  const top = `<header class="page-heading library-heading"><h1 data-i18n>书库</h1>
    <button class="action-button primary" id="import-book">${actionLabel("upload", "导入书稿")}</button></header>`;
  if (!books.length) {
    setPage(`<div class="library-page">${top}<section class="panel empty"><span class="empty-icon">${icon("book")}</span>
      <h2 data-i18n>还没有书稿</h2><p class="muted" data-i18n>导入 TXT 或粘贴文字，开始制作第一本有声书。</p></section></div>`);
  } else {
    const next = books.find(book => book.id === state.lastBook) ?? books[0];
    const last = state.lastChapter[next.id];
    const recent = state.recentPreview;
    setPage(`<div class="library-page">${top}<div class="library-layout">
      <div class="toolbar library-controls">
        <div><h2 data-i18n>全部书稿</h2><small id="book-count"></small></div>
        <label class="book-search">${icon("lens")}<input type="search" id="book-search"
          data-i18n-aria-label="搜索书名" data-i18n-placeholder="搜索书名"></label></div>
      <section class="library-grid" id="book-grid" data-i18n-aria-label="全部书稿"></section>
      <aside class="library-rail">
        <section class="panel featured"><h2 data-i18n>继续制作</h2><div class="featured-book">${cover(next)}
          <div class="stack compact"><h3 class="truncate">${safe(next.title)}</h3>${last ? `<p class="muted truncate">${safe(last.title)}</p>` : ""}
            <div class="book-progress"><small>${message("{done} / {total} 章已生成", { done: next.generated, total: next.chapters })}</small>
              <progress max="${next.chapters || 1}" value="${next.generated}" data-i18n-aria-label="全书进度"></progress></div>
            <div><a class="button action-button primary" href="#studio/${next.id}${last ? `/${last.id}` : ""}">${actionLabel("arrow", "打开制作台")}</a></div>
          </div></div></section>
        <section class="panel recent-preview"><h2 data-i18n>最近试听</h2>
          ${recent ? `<h3 class="truncate">${safe(recent.chapter.title)}</h3><p class="muted truncate">${safe(recent.bookTitle)} · ${message("片段 {index}", { index: recent.index + 1 })}</p>
            ${wavePlayer("recent-audio", recent.audio)}` : '<p class="muted" data-i18n>试听片段后会显示在这里。</p>'}</section>
      </aside></div></div>`);
    const refresh = () => {
      const search = $("#book-search").value.trim().toLocaleLowerCase();
      const filtered = books.filter(book => book.title.toLocaleLowerCase().includes(search));
      const grid = $("#book-grid");
      grid.innerHTML = filtered.map(book => `<a class="book-card" href="#studio/${book.id}">
        ${cover(book)}<div class="book-caption"><h3 class="truncate">${safe(book.title)}</h3>
          <div class="book-stat"><small>${message("{total} 章", { total: book.chapters })}</small>
            ${book.chapters && book.chapters === book.generated ? '<small class="ok" data-i18n>已完成</small>'
              : `<small class="mono" ${messageAttrs("{done} / {total}", { done: book.generated, total: book.chapters })}></small>`}</div>
          <progress max="${book.chapters || 1}" value="${book.generated}" data-i18n-aria-label="全书进度"></progress></div></a>`).join("")
        || '<p class="muted" data-i18n>没有符合条件的书稿</p>';
      setMessage($("#book-count"), "{count} 本书稿", { count: filtered.length });
      translate(grid);
    };
    refresh();
    on($("#book-search"), refresh, "input");
  }
  on($("#import-book"), () => $("#import-dialog").showModal());
}

function optionsPanel(element, definitions, values = {}, openAI = false) {
  const entries = Object.entries(definitions ?? {});
  element.onchange = null;
  if (!entries.length) {
    element.innerHTML = '<p class="muted" data-i18n>当前引擎使用固定朗读参数。</p>';
    translate(element);
    return () => ({});
  }
  element.innerHTML = entries.map(([key, spec], index) => {
    const current = own(values, key) ? values[key] : spec.default;
    const label = `<span>${openAI ? message(spec.label) : safe(spec.label)}${spec.required ? " *" : ""}</span>`;
    const name = `data-option="${index}"`;
    const required = spec.required ? " required" : "";
    let control;
    switch (spec.type) {
      case "boolean": control = `<select ${name}${required}><option value="" data-i18n>沿用默认值</option>
        <option value="true" ${current === true ? "selected" : ""} data-i18n>开启</option>
        <option value="false" ${current === false ? "selected" : ""} data-i18n>关闭</option></select>`; break;
      case "integer":
      case "number": {
        const slider = spec.type === "integer" && [spec.min, spec.max, spec.default, current].every(Number.isSafeInteger)
          && spec.min < spec.max && current >= spec.min && current <= spec.max;
        if (slider) return `<label data-optional="${index}">
          <span class="range-caption">${label}<span class="range-value" aria-hidden="true">${current}</span></span>
          <input type="range" ${name} min="${spec.min}" max="${spec.max}" value="${current}" step="1">
          <span class="range-limits" aria-hidden="true"><span>${spec.min}</span><span>${spec.max}</span></span></label>`;
        control = `<input type="number" ${name}${required} value="${attr(current)}"
          step="${spec.type === "integer" ? 1 : "any"}" ${spec.min == null ? "" : `min="${spec.min}"`} ${spec.max == null ? "" : `max="${spec.max}"`}>`;
        break;
      }
      case "select":
      case "multi_select": {
        const multiple = spec.type === "multi_select";
        const selected = value => multiple
          ? (Array.isArray(current) && current.some(item => JSON.stringify(item) === JSON.stringify(value)))
          : JSON.stringify(value) === JSON.stringify(current);
        control = `<select ${name}${required} ${multiple ? 'multiple size="3"' : ""}>${multiple ? "" : '<option value="" data-i18n>沿用默认值</option>'}
          ${spec.choices.map((value, index) => `<option value="${index}" ${selected(value) ? "selected" : ""}>${safe(typeof value === "string" ? value : JSON.stringify(value))}</option>`).join("")}</select>`;
        break;
      }
      case "object":
      case "array": control = `<textarea ${name}${required} rows="3" class="mono">${safe(current == null ? "" : pretty(current))}</textarea>`; break;
      default: control = `<input ${name}${required} value="${attr(current)}">`;
    }
    return `<label data-optional="${index}">${label}${control}</label>`;
  }).join("");
  translate(element);
  enhanceSelects(element);
  const controls = $$("[data-option]", element);
  for (const control of controls.filter(input => input.type === "range")) {
    const output = $(".range-value", control.parentElement);
    const min = Number(control.min), span = Number(control.max) - min;
    const update = () => {
      output.textContent = control.value;
      control.style.setProperty("--range-progress", `${100 * (Number(control.value) - min) / span}%`);
    };
    control.addEventListener("input", update);
    update();
  }
  function valueAt(index) {
    const [, spec] = entries[index];
    const control = controls[index];
    const raw = control.value;
    if (spec.type === "multi_select") {
      const selected = Array.from(control.selectedOptions, option => spec.choices[Number(option.value)]);
      return selected.length ? selected : (spec.default != null ? [] : undefined);
    }
    if (raw === "") return undefined;
    if (spec.type === "boolean") return raw === "true";
    if (spec.type === "integer" || spec.type === "number") return Number(raw);
    if (spec.type === "select") return spec.choices[Number(raw)];
    if (spec.type === "object" || spec.type === "array") return readJSON(raw, spec.label);
    return raw;
  }
  function showConditional() {
    for (const [index, [, spec]] of entries.entries()) {
      if (!spec.when) continue;
      const controller = entries.findIndex(([key]) => key === spec.when.option);
      let value;
      try { value = valueAt(controller) ?? entries[controller][1].default; } catch { value = undefined; }
      const visible = JSON.stringify(value) === JSON.stringify(spec.when.equals);
      const field = $(`[data-optional="${index}"]`, element);
      field.hidden = !visible;
      controls[index].disabled = !visible;
      const trigger = $(".select-trigger", field);
      if (trigger) trigger.disabled = !visible;
    }
  }
  showConditional();
  element.onchange = showConditional;
  return (validate = true, only = null) => {
    const result = Object.create(null);
    for (const [index, [key]] of entries.entries()) {
      const control = controls[index];
      if (control.disabled || (only && !only.has(key))) continue;
      if (validate && !control.reportValidity()) throw new Error("请检查朗读参数");
      const value = valueAt(index);
      if (value !== undefined) result[key] = value;
    }
    return result;
  };
}

function readJSON(text, label, fallback) {
  if (!text.trim() && fallback !== undefined) return fallback;
  try { return JSON.parse(text); }
  catch { throw new MessageError("{label}的 JSON 格式有误", { label }); }
}

function tokensPanel(element, names, existing = {}) {
  const oldInputs = new Map($$("[data-token]", element).map(input => [input.dataset.token, input.value]));
  element.innerHTML = names.map((name, index) => {
    const stored = existing[name]?.source === "database";
    const label = name === "api_key" || names.length === 1 ? "Token" : `Token · ${name}`;
    const placeholder = stored ? "已保存，留空沿用" : "输入 Token";
    const id = `${element.id}-token-${index}`;
    return `<div class="token-field"><label for="${id}">${safe(label)}</label><div>
      <input id="${id}" type="password" autocomplete="new-password" spellcheck="false"
        data-token="${attr(name)}" value="${attr(oldInputs.get(name))}" data-i18n-placeholder="${placeholder}">
      <button type="button" data-i18n-aria-label="显示 {label}" data-i18n-params="${attr(JSON.stringify({ label }))}"
        aria-controls="${id}" data-token-visible="false" class="token-visibility">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
          <path d="M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6S2 12 2 12z M12 9.5a2.5 2.5 0 1 0 .01 0"/>
          <path class="token-slash" d="M4 4l16 16"/>
        </svg>
      </button></div></div>`;
  }).join("");
  translate(element);
  for (const button of $$(".token-visibility", element)) {
    button.addEventListener("click", () => {
      const input = button.previousElementSibling;
      const visible = input.type === "password";
      input.type = visible ? "text" : "password";
      button.dataset.tokenVisible = String(visible);
      button.dataset.i18nAriaLabel = visible ? "隐藏 {label}" : "显示 {label}";
      translate(button);
    });
  }
  return () => {
    const result = Object.create(null);
    for (const input of $$("[data-token]", element)) {
      const key = input.dataset.token;
      const value = input.value.trim();
      if (value) result[key] = value;
      else if (existing[key]?.source !== "database") throw new Error("请填写 Token");
    }
    return result;
  };
}

async function showStudio(bookId, chapterId, active) {
  const [engines, books] = await Promise.all([api("/api/engines"), listBooks()]);
  if (!bookId) {
    bookId = books.find(book => book.id === state.lastBook)?.id ?? books[0]?.id;
  }
  if (!active()) return;
  if (!bookId) {
    setPage(`<header class="page-heading"><h1 data-i18n>制作台</h1></header><section class="panel empty"><h2 data-i18n>先选择一本书稿</h2>
      <a class="button action-button primary" href="#library">${actionLabel("book", "打开书库")}</a></section>`);
    return;
  }
  const book = await api(`/api/books/${bookId}`);
  chapterId ??= state.lastChapter[bookId]?.id;
  const chapter = book.chapters.find(item => item.id === chapterId) ?? book.chapters[0];
  const view = await api(`/api/chapters/${chapter.id}`);
  if (!active()) return;
  const chapterScroll = state.lastBook === bookId ? $(".chapter-list")?.scrollTop ?? 0 : 0;
  state.engines = engines;
  state.lastBook = bookId;
  state.lastChapter[bookId] = chapter;
  const work = { book, view, voice: { engine: view.engine, options: view.options }, index: 0, job: view.job, full: false, dirty: false };
  state.work = work;
  const summary = books.find(item => item.id === bookId);
  const generated = summary?.generated ?? 0;
  setPage(`<article class="studio">
    <header class="studio-heading"><div class="studio-book">${cover(book, summary?.cover)}<h1 class="truncate">${safe(book.title)}</h1>
      <p class="muted" ${messageAttrs("{total} 章", { total: book.chapters.length })}></p></div>
      <div class="studio-actions">
        <button type="button" class="action-button danger" id="delete-book" aria-haspopup="dialog">${actionLabel("trash", "删除书籍")}</button>
        <button class="action-button" id="export-audio">${actionLabel("download", "导出音频")}</button></div></header>
      <button class="action-button primary" id="generate-chapter">${actionLabel("wave", "生成本章")}</button>
    <div class="studio-grid">
      <aside class="panel chapter-panel"><div class="section-heading">${panelHeading("book", "章节目录")}
        <button class="action-button soft" id="edit-structure">${icon("pencil")}<span class="truncate" data-i18n>调整分章</span></button></div>
        <ol class="chapter-list">${book.chapters.map((item, index) => `<li><a href="#studio/${book.id}/${item.id}" ${item.id === chapter.id ? 'aria-current="page"' : ""}>
          <span class="chapter-number mono">${ordinal(index)}</span><span class="chapter-link-title"><span class="truncate">${safe(item.title)}</span>
          ${item.id === chapter.id ? '<small id="current-chapter-progress" class="truncate" hidden></small>' : ""}</span>
          ${item.id === chapter.id ? icon("wave") : ""}</a></li>`).join("")}</ol>
        <div class="chapter-picker"><label><span class="sr-only" data-i18n>选择章节</span><select id="studio-chapter">
          ${book.chapters.map((item, index) => `<option value="${item.id}" ${item.id === chapter.id ? "selected" : ""}>${ordinal(index)}. ${safe(item.title)}</option>`).join("")}
          </select></label></div>
        <div class="book-actions">
          <button class="action-button soft" type="button" id="export-book-audio">${icon("package")}
            <span id="book-export-label" class="truncate" data-i18n>打包导出音频</span></button>
          <button class="action-button primary" type="button" id="batch-generate" aria-haspopup="dialog">${actionLabel("wave", "批量生成")}</button></div>
        <div class="book-progress studio-book-progress"><div class="book-stat"><small data-i18n>全书进度</small>
          <small class="mono" id="studio-book-count" ${messageAttrs("{done} / {total}", { done: generated, total: book.chapters.length })}></small></div>
          <progress id="studio-book-progress" max="${book.chapters.length}" value="${generated}" data-i18n-aria-label="全书进度"></progress></div>
      </aside>
      <div class="panel studio-editor"><section class="panel stack editor-panel"><div class="section-heading chapter-heading"><div><h2 class="truncate">${safe(chapter.title)}</h2><p id="span-count" class="muted"></p></div>
        <button class="action-button soft" id="edit-full">${icon("pencil")}<span class="truncate" data-i18n>编辑整章</span></button></div>
        <div class="track-selector" id="track-selector"><span class="muted" data-i18n>片段</span>
          <div class="tracks"><ol class="track-list" id="tracks"></ol></div></div>
        <div class="reading"><div class="reading-heading"><label for="chapter-text">${icon("pencil")}<span id="edit-label"></span></label>
          <small id="edit-status" class="ok"></small></div>
          <textarea id="chapter-text" rows="5"></textarea>
          <div class="reading-footer"><button class="action-button soft" id="save-text">${actionLabel("check", "保存正文")}</button><small id="character-count"></small></div></div>
        <div class="actions segment-actions"><button class="action-button" id="previous-span">${actionLabel("left", "上一段")}</button>
          <button class="action-button" id="next-span">${actionLabel("right", "下一段")}</button>
          <button class="action-button soft" id="redo-span">${actionLabel("refresh", "重做选段")}</button></div></section>
        <section class="panel player"><div class="section-heading preview-heading">${panelHeading("headphones", "片段试听")}
          <small id="studio-audio-label"></small></div>
          ${wavePlayer("studio-audio")}
          <div class="actions"><button class="action-button soft" id="preview-span">${actionLabel("headphones", "试听选段")}</button>
            <button class="action-button" id="play-chapter">${actionLabel("play", "播放本章")}</button>
            <a id="audio-download" class="button action-button" hidden>${actionLabel("download", "下载 MP3")}</a></div></section>
      </div>
      <aside class="studio-side"><section class="panel stack voice-panel">
        <div class="stack voice-header">${panelHeading("sliders", "朗读设置")}
          <label data-i18n>语音引擎<select id="studio-engine"><option value="" data-i18n>选择语音引擎</option>${state.engines.map(engine =>
            `<option value="${engine.id}" ${engine.id === view.engine ? "selected" : ""}>${safe(engine.provider.name)}</option>`).join("")}</select></label>
          ${state.engines.length ? "" : `<div><a class="button action-button soft" href="#settings/engines">${actionLabel("sliders", "配置语音引擎")}</a></div>`}</div>
        <div id="studio-options" class="stack compact"></div>
        <div class="actions voice-actions"><button class="action-button soft" id="save-chapter-voice">${actionLabel("file", "设为本章")}</button>
          <button class="action-button soft" id="save-book-voice">${actionLabel("book", "设为全书默认")}</button>
          <button class="action-button" id="inherit-voice">${actionLabel("inherit", "继承书籍设置")}</button></div>
        </section><section id="job" class="panel job" aria-live="polite"></section></aside>
    </div>
    <dialog class="delete-dialog" id="delete-book-dialog" aria-labelledby="delete-book-heading" aria-describedby="delete-book-description">
      <form>
        <h2 id="delete-book-heading" data-i18n>删除书籍？</h2>
        <div id="delete-book-description" class="stack compact">
          <p ${messageAttrs("将删除「{name}」及其原稿、章节、生成任务和音频。", { name: book.title })}></p>
          <p class="muted" data-i18n>此操作无法撤销。</p>
        </div>
        <p class="error" role="alert" hidden></p>
        <div class="dialog-actions"><button type="button" class="action-button" autofocus>${actionLabel("close", "取消")}</button>
          <button type="submit" class="action-button primary danger">${actionLabel("trash", "确认删除")}</button></div>
      </form>
    </dialog>
    <dialog class="batch-dialog" id="batch-generate-dialog" aria-labelledby="batch-generate-heading" aria-describedby="batch-generate-description">
      <form>
        <h2 id="batch-generate-heading" data-i18n>批量生成章节？</h2>
        <div id="batch-generate-description" class="stack compact">
          <p ${messageAttrs("将按顺序为「{name}」中尚未完成的章节创建任务。", { name: book.title })}></p>
          <p class="muted" data-i18n>使用已保存的正文和朗读设置。合成可能计费。</p>
        </div>
        <div id="batch-generate-result" class="stack compact" hidden>
          <p id="batch-generate-summary" role="status"></p>
          <p class="muted" data-i18n>以下章节需要单独处理。</p>
          <ul class="batch-issues"></ul>
        </div>
        <p class="error" role="alert" hidden></p>
        <div class="dialog-actions"><button type="button" class="action-button" autofocus>${actionLabel("close", "取消")}</button>
          <button type="submit" class="action-button primary">${actionLabel("wave", "确认生成")}</button></div>
      </form>
    </dialog></article>`);
  drawWorkOptions(work);
  drawTracks(work);
  drawEditor(work);
  drawJob(work);
  const chapterList = $(".chapter-list");
  if (chapterList.clientHeight) {
    chapterList.scrollTop = chapterScroll;
    const selected = $("a[aria-current=page]", chapterList).getBoundingClientRect();
    const viewport = chapterList.getBoundingClientRect();
    chapterList.scrollTop += Math.min(0, selected.top - viewport.top) + Math.max(0, selected.bottom - viewport.bottom);
  }
  on($("#studio-engine"), async e => {
    work.voice = { engine: e.target.value || null, options: {} };
    drawWorkOptions(work);
    await refreshWork(work, true);
  }, "change");
  on($("#studio-options"), async () => {
    clearTimeout(workTimer);
    workTimer = setTimeout(() => {
      if (state.work !== work) return;
      try {
        work.voice = readVoice(work);
        void refreshWork(work, false).catch(toastError);
      } catch (error) { toastError(error); }
    }, 130);
  }, "change");
  on($("#chapter-text"), e => {
    work.dirty = e.currentTarget.value !== work.editor.initialText;
    drawEditorStatus(work);
  }, "input");
  on($("#studio-chapter"), e => {
    const choice = e.target.value;
    e.target.value = chapter.id;
    e.target.dispatchEvent(new Event("localechange"));
    if (choice !== chapter.id) go(`studio/${book.id}/${choice}`);
  }, "change");
  click("#edit-full", () => {
    if (work.saving) return;
    if (work.dirty && !confirm(t("放弃未保存的正文修改？"))) return;
    work.full = Boolean(work.view.spans.length) && !work.full;
    drawEditor(work);
  });
  on($("#previous-span"), () => selectSpan(work, work.index - 1));
  on($("#next-span"), () => selectSpan(work, work.index + 1));
  click("#save-text", () => saveText(work));
  click("#preview-span", () => previewSpan(work, false));
  click("#redo-span", () => previewSpan(work, true));
  on($("#generate-chapter"), async () => {
    if (work.submitting || state.work !== work) return;
    work.submitting = true;
    syncGenerateButton(work);
    try {
      if (work.dirty && !await saveText(work)) return;
      await submit(work, null, false);
    } finally {
      work.submitting = false;
      syncGenerateButton(work);
    }
  });
  click("#export-audio", () => exportChapter(work, true));
  click("#export-book-audio", () => exportBook(book.id));
  bindBatchGeneration(work);
  const dialog = $("#delete-book-dialog");
  let bookRemoved = false;
  const forgetBook = () => {
    bookRemoved = true;
    work.dirty = false;
    delete state.lastChapter[book.id];
    if (state.lastBook === book.id) state.lastBook = null;
    if (state.recentPreview?.chapter.book === book.id) state.recentPreview = null;
  };
  on(dialog, () => {
    if (bookRemoved && state.work?.book.id === book.id) {
      state.work = null;
      $(".primary-navigation [data-nav=library]").focus({ preventScroll: true });
      go("library");
    }
  }, "close");
  bindDeleteDialog($("#delete-book"), dialog, async () => {
    work.deleting = true;
    try {
      await api(`/api/books/${book.id}`, "DELETE");
    } catch (error) {
      if (error.code === "book_cleanup_failed") {
        forgetBook();
        $("#delete-book-description", dialog).hidden = true;
        dialog.removeAttribute("aria-describedby");
        setMessage($("button[type=button] span", dialog), "返回书库");
      } else if (!bookRemoved) {
        work.deleting = false;
        void updateJob(work).catch(toastError);
      }
      throw error;
    }
    forgetBook();
    dialog.close();
    toast("书籍已删除");
  }, () => bookRemoved ? "重试清理" : "确认删除");
  click("#play-chapter", () => exportChapter(work, false));
  click("#save-chapter-voice", async () => {
    await api(`/api/chapters/${chapter.id}/voice`, "PUT", readVoice(work));
    toast("已保存本章朗读设置");
  });
  click("#save-book-voice", async () => {
    await api(`/api/books/${book.id}/voice`, "PUT", readVoice(work));
    toast("已保存全书默认朗读设置");
  });
  click("#inherit-voice", async () => {
    if (work.dirty && !confirm(t("放弃未保存的正文修改？"))) return;
    await api(`/api/chapters/${chapter.id}/voice`, "PUT", null);
    if (state.work === work) await route();
    toast("本章已继承书籍设置");
  });
  click("#edit-structure", () => showStructure(work));
  void updateJob(work).catch(toastError);
}

function drawWorkOptions(work) {
  const engine = state.engines.find(item => item.id === work.voice.engine);
  const host = $("#studio-options");
  host.replaceChildren();
  host.scrollTop = 0;
  if (!engine) { work.readOptions = () => ({}); return; }
  work.readOptions = optionsPanel(host, engine.provider.options, work.voice.options, Boolean(engine.openai));
}

function readVoice(work) {
  if (!work.voice.engine) throw new Error("请先选择语音引擎");
  return { engine: work.voice.engine, options: work.readOptions() };
}

const ordinal = index => String(index + 1).padStart(2, "0");

function drawTracks(work) {
  const list = $("#tracks");
  const focused = document.activeElement?.dataset.span;
  const spans = work.view.spans;
  const summary = $("#span-count");
  const current = $("#current-chapter-progress");
  work.readySpans = spans.filter(span => span.audio || span.silent).length;
  summary.className = work.view.plan_error ? "error" : "muted";
  if (work.view.plan_error) setMessage(summary, "{error}", { error: work.view.plan_error });
  else setMessage(summary, spans.length ? "{done} / {total} 个片段就绪" : "", { done: work.readySpans, total: spans.length });
  current.hidden = !spans.length;
  setMessage(current, "{done} / {total} 片段", { done: work.readySpans, total: spans.length });
  $("#track-selector").hidden = !spans.length;
  list.innerHTML = spans.map(item => `<li><button type="button" data-span="${item.index}" ${item.audio ? 'data-ready="true"' : ""}
    data-tooltip="${attr(item.text.trim().slice(0, 96))}" aria-pressed="${!work.full && item.index === work.index}">
    <span class="mono" aria-hidden="true">${ordinal(item.index)}</span><span class="sr-only">${message("片段 {index}", { index: item.index + 1 })}
      · ${message(item.audio ? "可播放" : item.silent ? "空白" : "未生成")}</span></button></li>`).join("");
  translate(list);
  for (const button of $$("[data-span]", list)) on(button, () => selectSpan(work, Number(button.dataset.span)));
  if (focused !== undefined) $(`[data-span="${focused}"]`, list)?.focus({ preventScroll: true });
  syncSegmentNavigation(work);
}

function syncSegmentNavigation(work) {
  const count = work.view.spans.length;
  $("#edit-full").disabled = !count;
  $("#previous-span").disabled = !count || work.index <= 0;
  $("#next-span").disabled = work.index + 1 >= count;
  $(".segment-actions").hidden = !count;
}

function selectSpan(work, index) {
  if (work.saving || !work.view.spans[index] || (index === work.index && !work.full)) return;
  if (work.dirty && !confirm(t("放弃未保存的正文修改？"))) return;
  work.index = index;
  work.full = false;
  const button = $(`[data-span="${index}"]`);
  const tracks = $(".tracks");
  if (button) {
    const { offsetTop, offsetHeight } = button;
    if (offsetTop < tracks.scrollTop) tracks.scrollTop = offsetTop;
    else if (offsetTop + offsetHeight > tracks.scrollTop + tracks.clientHeight) {
      tracks.scrollTop = offsetTop + offsetHeight - tracks.clientHeight;
    }
  }
  drawEditor(work);
}

function drawEditorStatus(work) {
  const status = $("#edit-status");
  status.className = work.dirty ? "muted" : "ok";
  setMessage(status, work.dirty ? "未保存" : "已保存");
  let count = 0;
  for (const _ of $("#chapter-text").value) count++;
  setMessage($("#character-count"), "{count} 字", { count });
}

function drawEditor(work) {
  const span = work.view.spans[work.index];
  work.dirty = false;
  const full = work.full || !span;
  const editor = $("#chapter-text");
  editor.value = full ? work.view.text : span.text;
  work.editor = { view: work.view, span: full ? null : span, initialText: editor.value };
  setMessage($("#edit-label"), full ? "章节正文" : "片段正文");
  setMessage($("#edit-full span"), work.full ? "返回选段" : "编辑整章");
  $("#preview-span").disabled = full || span.silent;
  $("#redo-span").disabled = full || span.silent;
  $("#tracks [aria-pressed=true]")?.setAttribute("aria-pressed", "false");
  if (!full) $(`[data-span="${work.index}"]`)?.setAttribute("aria-pressed", "true");
  syncSegmentNavigation(work);
  drawEditorStatus(work);
}

async function refreshWork(work, editor, inherited = false) {
  if (state.work !== work) return;
  const id = work.view.chapter.id;
  const version = (work.requestVersion ?? 0) + 1;
  work.requestVersion = version;
  const previousJob = work.job;
  const response = inherited || !work.voice.engine
    ? await api(`/api/chapters/${id}`)
    : await api(`/api/chapters/${id}/view`, "POST", work.voice);
  if (state.work !== work || work.requestVersion !== version) return;
  const previous = work.view.spans[work.index];
  work.view = response;
  if (work.job === previousJob) work.job = response.job;
  work.index = Math.max(0, Math.min(work.index, response.spans.length - 1));
  drawTracks(work);
  const selected = response.spans[work.index];
  if (!work.dirty && (editor || work.editor.view.chapter.revision !== response.chapter.revision
    || previous?.start !== selected?.start || previous?.end !== selected?.end)) drawEditor(work);
  drawJob(work);
}

function syncGenerateButton(work) {
  if (state.work !== work) return;
  const action = $("#generate-chapter");
  if (action) action.disabled = Boolean(work.submitting || work.job?.active);
}

async function refreshBookProgress(work) {
  const request = api("/api/books");
  work.bookProgressRequest = request;
  const books = await request;
  if (state.work !== work || work.bookProgressRequest !== request) return;
  const book = books.find(item => item.id === work.book.id);
  if (!book) return;
  setMessage($("#studio-book-count"), "{done} / {total}", { done: book.generated, total: book.chapters });
  $("#studio-book-progress").max = book.chapters;
  $("#studio-book-progress").value = book.generated;
}

function scheduleBookProgress(work) {
  if (work.bookProgressTimer) return;
  work.bookProgressTimer = setTimeout(() => {
    work.bookProgressTimer = null;
    if (state.work === work && !work.deleting) void refreshBookProgress(work).catch(toastError);
  }, 500);
}

function drawJob(work) {
  if (state.work !== work) return;
  syncGenerateButton(work);
  const job = work.job;
  const element = $("#job");
  if (!element) return;
  const previous = work.renderedJob;
  const sameJob = previous?.id === job?.id;
  work.renderedJob = job;
  if (job && !job.active && (!sameJob || previous.active || previous.done !== job.done)) {
    void refreshBookProgress(work).catch(toastError);
  }
  const total = work.view.spans.length;
  const chapterProgress = total ? `<div class="job-summary"><strong ${messageAttrs("{done} / {total}", { done: work.readySpans, total })}></strong>
    <small data-i18n>个片段就绪</small></div>
    <progress max="${total}" value="${work.readySpans}" data-i18n-aria-label="本章合成"></progress>` : "";
  if (!job) {
    work.jobMarkup = "";
    element.innerHTML = `<div class="stack compact">${panelHeading("wave", "本章合成")}${chapterProgress}
      <p class="muted" data-i18n>当前正文版本还没有合成任务。</p></div>`;
    translate(element);
    return;
  }
  const errors = job.segments.filter(item => item.error);
  const unknown = errors.some(item => item.state === "unknown" && !item.resumable);
  const canRetry = job.stopped || errors.some(item => ["failed", "unknown"].includes(item.state));
  const label = job.active ? "生成中" : job.done === job.total ? "任务完成" : job.stopped ? "已停止" : "等待处理";
  const command = job.active && !job.stopped ? "stop" : !job.active && canRetry ? "retry" : null;
  const disabled = work.jobActionPending ? "disabled" : "";
  const action = command === "stop"
    ? `<button class="action-button" id="stop-job" ${disabled}>${actionLabel("stop", "停止派发")}</button>`
    : command === "retry"
      ? `<button class="action-button soft" id="retry-job" ${disabled}>${actionLabel("refresh", unknown ? "确认重试" : "继续任务")}</button>`
      : "";
  const markup = `<div class="stack compact">
    <div class="job-head">${panelHeading("wave", "本章合成")}<span class="pill" data-i18n>${label}</span></div>
    ${chapterProgress || `<progress max="${job.total || 1}" value="${job.done}" data-i18n-aria-label="合成进度"></progress>`}
    ${job.active || job.total !== total || job.done !== work.readySpans
      ? `<small ${messageAttrs("任务 {done} / {total} 片段", { done: job.done, total: job.total })}></small>` : ""}</div>
    ${errors.length ? `<div class="job-errors" tabindex="0">${errors.slice(0, 4).map(item => `<p class="job-warning">
      ${message("片段 {index}", { index: item.index + 1 })} · ${message("{error}", { error: item.error })}</p>`).join("")}</div>` : ""}
    ${action ? `<div class="actions">${action}</div>` : ""}`;
  if (sameJob && work.jobMarkup === markup) return;
  const previousErrors = sameJob ? $(".job-errors", element) : null;
  const errorScroll = previousErrors?.scrollTop ?? 0;
  const errorsFocused = previousErrors && previousErrors === document.activeElement;
  const focusedAction = sameJob ? $("button:focus", element)?.id : null;
  work.jobMarkup = markup;
  element.innerHTML = markup;
  translate(element);
  const errorList = $(".job-errors", element);
  if (errorList) {
    errorList.scrollTop = errorScroll;
    if (errorsFocused) errorList.focus({ preventScroll: true });
  }
  if (command) {
    const selector = `#${command}-job`;
    if (focusedAction === `${command}-job`) $(selector, element).focus({ preventScroll: true });
    click(selector, async () => {
      if (work.jobActionPending) return;
      if (command === "retry" && unknown && !confirm(t("部分请求可能已在厂商处计费。确认重新提交结果未知的片段？"))) return;
      work.jobActionPending = true;
      try {
        const payload = command === "retry" ? { confirm_unknown: unknown } : {};
        work.job = await api(`/api/jobs/${job.id}/${command}`, "POST", payload);
      } finally {
        work.jobActionPending = false;
        drawJob(work);
      }
      await updateJob(work);
    }, element);
  }
}

async function saveText(work) {
  if (state.work !== work || work.saving) return null;
  const editor = $("#chapter-text");
  const { view, span, initialText } = work.editor;
  const raw = editor.value;
  if (raw === initialText) {
    work.dirty = false;
    drawEditorStatus(work);
    return view.chapter;
  }
  let text = raw;
  if (span) {
    const bytes = new TextEncoder().encode(view.text);
    const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
    text = decoder.decode(bytes.subarray(0, span.start)) + raw + decoder.decode(bytes.subarray(span.end));
  }
  work.saving = true;
  editor.readOnly = true;
  try {
    const chapter = await api(`/api/chapters/${view.chapter.id}`, "PUT", { revision: view.chapter.revision, text });
    if (state.work !== work) return null;
    work.view = { ...work.view, chapter, text };
    const index = work.book.chapters.findIndex(item => item.id === chapter.id);
    if (index >= 0) work.book.chapters[index] = chapter;
    work.dirty = false;
    await refreshWork(work, true);
    void refreshBookProgress(work).catch(toastError);
    toast("正文已保存");
    return state.work === work ? chapter : null;
  } finally {
    work.saving = false;
    editor.readOnly = false;
  }
}

async function submit(work, index, force) {
  if (state.work !== work) return;
  work.voice = readVoice(work);
  const id = work.view.chapter.id;
  const span = work.view.spans[index];
  const job = await api(`/api/chapters/${id}/generate`, "POST", {
    revision: work.view.chapter.revision, voice: work.voice, index, force,
    range: span && [span.start, span.end]
  });
  if (state.work !== work) return;
  work.job = job;
  if (index !== null) work.pendingPreview = { job: job.id, index };
  drawJob(work);
  if (index === null && !job.active && job.done === job.total) {
    await refreshWork(work, false);
  }
  await updateJob(work);
}

async function previewSpan(work, force) {
  if (state.work !== work || work.saving) return;
  const { view, span } = work.editor;
  if (!span || span.silent) throw new Error("请选择含正文的片段");
  let revision = view.chapter.revision, end = span.end;
  if (work.dirty) {
    end = span.start + new TextEncoder().encode($("#chapter-text").value).length;
    const saved = await saveText(work);
    if (!saved) return;
    revision = saved.revision;
  }
  work.voice = readVoice(work);
  await refreshWork(work, false);
  if (state.work !== work || work.index !== span.index || work.full || work.dirty) return;
  const target = work.view.spans[span.index];
  if (work.view.chapter.revision !== revision || target?.start !== span.start || target.end !== end) {
    throw new Error("分段已变化，请重新加载片段");
  }
  if (target.silent) throw new Error("请选择含正文的片段");
  if (target.audio && !force) return playSegment(work, span.index, target.audio);
  await submit(work, span.index, force);
}

function playSegment(work, index, id) {
  state.recentPreview = { bookTitle: work.book.title, chapter: work.view.chapter, index, audio: id };
  setMessage($("#studio-audio-label"), "片段 {index}", { index: index + 1 });
  const audio = $("#studio-audio");
  player(audio, id);
  void audio.play().catch(() => {});
}

async function updateJob(work) {
  if (!work || state.work !== work || work.deleting) return;
  work.jobUpdatePending = true;
  if (work.jobUpdating) return;
  work.jobUpdating = true;
  try {
    while (work.jobUpdatePending && state.work === work && !work.deleting) {
      work.jobUpdatePending = false;
      const previous = work.job;
      const job = await api(`/api/chapters/${work.view.chapter.id}/job`);
      if (state.work !== work || work.deleting) return;
      if (work.job !== previous) {
        work.jobUpdatePending = true;
        continue;
      }
      work.job = job;
      if (job || previous) drawJob(work);
      if (job?.id !== previous?.id || job?.done !== previous?.done) await refreshWork(work, false);

      const pending = work.pendingPreview;
      if (state.work !== work || !pending) continue;
      const preview = work.job?.id === pending.job ? work.job : await api(`/api/jobs/${pending.job}`);
      if (state.work !== work || work.pendingPreview !== pending) continue;
      const item = preview.segments.find(part => part.index === pending.index);
      if (item?.audio) playSegment(work, pending.index, item.audio);
      if (item?.audio || !preview.active) work.pendingPreview = null;
    }
  } catch (error) {
    if (state.work === work && !work.deleting) throw error;
  } finally {
    work.jobUpdating = false;
  }
}

async function exportChapter(work, download) {
  if (state.work !== work || (work.dirty && !await saveText(work))) return;
  const audio = await api(`/api/chapters/${work.view.chapter.id}/export`, "POST", readVoice(work));
  if (state.work !== work) return;
  player($("#studio-audio"), audio.id);
  setMessage($("#studio-audio-label"), "本章音频");
  const link = $("#audio-download");
  link.href = `/api/audio/${audio.id}/download`;
  link.hidden = false;
  if (download) { link.click(); toast("本章 MP3 已导出"); }
  else await $("#studio-audio").play().catch(() => {});
}

async function exportBook(id) {
  const label = $("#book-export-label");
  setMessage(label, "正在打包音频…");
  try {
    const archive = await api(`/api/books/${id}/export`, "POST", {});
    const link = document.createElement("a");
    link.href = `/api/books/${id}/exports/${archive.id}`;
    link.download = "";
    link.click();
    toast("已打包 {total} 章音频", false, { total: archive.chapters });
  } finally {
    setMessage(label, "打包导出音频");
  }
}

async function showStructure(work) {
  const dialog = $("#structure-dialog");
  const book = await api(`/api/books/${work.book.id}`);
  if (state.work !== work || dialog.open) return;
  const items = book.chapters.map(chapter => ({ id: chapter.id, revision: chapter.revision, title: chapter.title }));
  let selected = Math.max(0, items.findIndex(item => item.id === work.view.chapter.id));
  const readText = async item => {
    if (item.text !== undefined) return item.text;
    const view = await api(`/api/chapters/${item.id}`);
    if (view.chapter.revision !== item.revision) throw new Error("分章或正文已修改，请刷新后再编辑");
    return view.text;
  };
  const draw = () => {
    openSelectMenu?.close();
    dialog.innerHTML = `<form id="structure-form"><div class="section-heading"><h2 id="structure-heading" data-i18n>调整分章</h2>
      <button type="button" class="icon-button" data-close data-i18n-aria-label="关闭弹窗">×</button></div>
      <label data-i18n>选择章节<select id="part-select">${items.map((chapter, index) =>
        `<option value="${index}" ${index === selected ? "selected" : ""}>${index + 1}. ${safe(chapter.title)}</option>`).join("")}</select></label>
      <label data-i18n>章名<input required id="part-title" value="${attr(items[selected].title)}"></label>
      <label data-i18n>正文<textarea rows="9" id="part-text"></textarea></label>
      <div class="actions"><button type="button" class="action-button" id="part-up" ${selected === 0 ? "disabled" : ""}>${actionLabel("up", "上移")}</button>
        <button type="button" class="action-button" id="part-down" ${selected + 1 === items.length ? "disabled" : ""}>${actionLabel("down", "下移")}</button>
        <button type="button" class="action-button soft" id="part-split">${actionLabel("split", "在光标处拆章")}</button>
        <button type="button" class="action-button soft" id="part-merge" ${selected + 1 === items.length ? "disabled" : ""}>${actionLabel("link", "合并下一章")}</button></div>
      <p id="structure-error" class="error" role="alert" hidden></p>
      <div class="dialog-actions"><button type="button" class="action-button" data-close>${actionLabel("close", "取消")}</button>
        <button class="action-button primary" type="submit">${actionLabel("check", "保存分章")}</button></div></form>`;
    const item = items[selected];
    const box = $("#part-text", dialog);
    const form = $("#structure-form", dialog);
    const submitButton = $("button[type=submit]", dialog);
    const feedback = $("#structure-error", dialog);
    const reportError = error => {
      if (!form.isConnected || !dialog.open) return;
      setError(feedback, error);
      feedback.hidden = false;
    };
    if (item.text === undefined) {
      box.dataset.i18nPlaceholder = "正在读取正文…";
      box.disabled = true;
      void readText(item).then(text => {
        if (!form.isConnected || !dialog.open) return;
        box.value = text;
        box.disabled = false;
        delete box.dataset.i18nPlaceholder;
        box.removeAttribute("placeholder");
      }).catch(reportError);
    } else box.value = item.text;
    translate(dialog);
    enhanceSelects(dialog);
    on(box, () => { item.text = box.value; }, "input");
    on($("#part-title", dialog), e => { item.title = e.target.value; }, "input");
    on($("#part-select", dialog), e => {
      selected = Number(e.target.value);
      draw();
      ($("#part-select-trigger", dialog) ?? $("#part-select", dialog)).focus({ preventScroll: true });
    }, "change");
    for (const [selector, step] of [["#part-up", -1], ["#part-down", 1]]) {
      click(selector, () => {
        const move = items.splice(selected, 1)[0];
        selected += step;
        items.splice(selected, 0, move);
        draw();
      }, dialog);
    }
    click("#part-split", () => {
      const offset = box.selectionStart;
      if (box.disabled || !box.value.slice(0, offset).trim() || !box.value.slice(offset).trim()) {
        throw new Error("请把光标放在两段正文之间");
      }
      item.text = box.value.slice(0, offset);
      items.splice(selected + 1, 0, { title: t("{title}（续）", { title: item.title }), text: box.value.slice(offset) });
      selected++;
      draw();
    }, dialog);
    click("#part-merge", async () => {
      if (box.disabled || submitButton.disabled) return;
      const next = items[selected + 1];
      submitButton.disabled = true;
      try {
        const tail = await readText(next);
        if (!dialog.open || !box.isConnected) return;
        item.text = `${box.value}\n\n${tail}`;
        items.splice(selected + 1, 1);
        draw();
      } catch (error) {
        reportError(error);
      } finally {
        submitButton.disabled = false;
      }
    }, dialog);
    for (const button of $$("[data-close]", dialog)) on(button, () => dialog.close());
    on(form, async e => {
      e.preventDefault();
      if (submitButton.disabled) return;
      if (work.dirty && !confirm(t("放弃未保存的正文修改？"))) return;
      submitButton.disabled = true;
      feedback.hidden = true;
      form.inert = true;
      try {
        await api(`/api/books/${book.id}/chapters`, "PUT", { structure_version: book.structure_version, chapters: items });
        if (!form.isConnected) return;
        dialog.close();
        toast("分章已保存");
        if (state.work === work) {
          work.dirty = false;
          go(`studio/${book.id}`);
        }
      } catch (error) {
        reportError(error);
      } finally {
        form.inert = false;
        submitButton.disabled = false;
      }
    }, "submit");
  };
  draw();
  dialog.addEventListener("close", () => openSelectMenu?.close(), { once: true });
  dialog.showModal();
}


function switchMarkup(id, label, checked) {
  return `<label class="check" data-i18n><input type="checkbox" role="switch" id="${id}" ${checked ? "checked" : ""}>${safe(label)}</label>`;
}

function preferenceSwitch(name, label, values) {
  return `<div class="preference-switch">${switchMarkup(`preference-${name}`, label, values[name])}</div>`;
}

function preferenceNumber(name, label, values, { unit, min = 1, max = Number.MAX_SAFE_INTEGER, step = 1 } = {}) {
  return `<label class="preference-number"><span id="label-${name}" data-i18n>${label}</span><span class="number-input">
    <input id="preference-${name}" type="number" required min="${min}" max="${max}" step="${step}" value="${attr(values[name])}"
      aria-labelledby="label-${name}" ${unit ? `aria-describedby="unit-${name}"` : ""}>
    ${unit ? `<span class="number-unit" id="unit-${name}" data-i18n>${unit}</span>` : ""}
  </span></label>`;
}

function setPreferencesPage(section, content, dependencies) {
  const values = state.settings[section];
  setSettingsPage(section, `<form class="stack" id="preferences-form">
    <div class="preferences-grid">${content}</div>
    <div class="dialog-actions"><button type="submit" class="action-button primary">${actionLabel("check", "保存设置")}</button></div>
  </form>`);
  const form = $("#preferences-form");
  const field = name => $(`#preference-${name}`, form);
  for (const [toggle, names] of Object.entries(dependencies)) {
    const sync = () => {
      for (const name of names) {
        const input = field(name);
        if (!field(toggle).checked && !input.validity.valid) input.value = values[name];
        input.disabled = !field(toggle).checked;
      }
    };
    sync();
    on(field(toggle), sync, "change");
  }
  const button = $("button[type=submit]", form);
  on(form, async event => {
    event.preventDefault();
    if (button.disabled) return;
    const next = Object.fromEntries(Object.keys(values).map(name => {
      const input = field(name);
      return [name, input.type === "checkbox" ? input.checked : input.valueAsNumber];
    }));
    button.disabled = true;
    try {
      await settings({ [section]: next });
      Object.assign(values, state.settings[section]);
      toast("设置已保存");
    } finally {
      button.disabled = false;
    }
  }, "submit");
}

function showSegmentation() {
  const values = state.settings.segmentation;
  setPreferencesPage("segmentation", `<section class="panel stack">
    <div class="preference-title">${preferenceSwitch("max_enabled", "分段最大长度", values)}</div>
    ${preferenceNumber("max_chars", "每段最多", values, { unit: "字" })}
    <div><p class="muted" data-i18n>超出上限时，优先在句号、感叹号或问号后切分。</p>
      <p class="muted" data-i18n>其次选择逗号等停顿处，同时遵守引擎的请求上限。</p></div>
  </section><section class="panel stack">
    <div class="preference-title">${preferenceSwitch("merge_enabled", "短分段合并", values)}</div>
    ${preferenceNumber("short_chars", "短段阈值", values, { unit: "字" })}
    <div><p class="muted" data-i18n>连续低于阈值的片段会合并，合并后仍受单段上限约束。</p>
      <p class="muted" data-i18n>阈值为 100 字时，连续的 30 字、40 字、20 字片段合为 90 字一段。</p></div>
  </section>`, { max_enabled: ["max_chars"], merge_enabled: ["short_chars"] });
}

function showNetwork() {
  const values = state.settings.network;
  const max = 2 ** 32 - 1;
  setPreferencesPage("network", `<section class="panel stack">
    <h2 data-i18n>连接与并发</h2>
    ${preferenceSwitch("concurrency_enabled", "请求并发", values)}
    ${preferenceNumber("concurrency", "最大并发数", values, { max })}
    <p class="muted" data-i18n>关闭后逐个发送。引擎设有上限时也会生效。</p>
    ${preferenceNumber("request_interval_ms", "请求最短间隔", values, { unit: "毫秒", min: 0, max })}
    <p class="muted" data-i18n>全局相邻两次请求的发起间隔，设为 0 不限制。</p>
    <hr>
    ${preferenceSwitch("http2", "HTTP/2", values)}
    <hr>
    ${preferenceSwitch("ssl_verify", "SSL 验证", values)}
  </section><section class="panel stack">
    <h2 data-i18n>超时与重试</h2>
    ${preferenceSwitch("timeout_enabled", "请求超时", values)}
    ${preferenceNumber("timeout_seconds", "超时时间", values, { unit: "秒", max })}
    <hr>
    ${preferenceSwitch("retry_enabled", "自动重试", values)}
    <div class="retry-fields">
      ${preferenceNumber("max_retries", "最大重试次数", values, { unit: "次", min: 0, max })}
      ${preferenceNumber("retry_delay_seconds", "初始重试延迟", values, { unit: "秒", min: 0, max, step: "any" })}
    </div>
    <p class="muted" data-i18n>首次按此延迟等待，之后按指数退避增加。</p>
  </section>`, {
    concurrency_enabled: ["concurrency"], timeout_enabled: ["timeout_seconds"],
    retry_enabled: ["max_retries", "retry_delay_seconds"]
  });
}

function bindBatchGeneration(work) {
  const dialog = $("#batch-generate-dialog");
  const heading = $("#batch-generate-heading", dialog);
  const description = $("#batch-generate-description", dialog);
  const result = $("#batch-generate-result", dialog);
  const summary = $("#batch-generate-summary", result);
  const issues = $(".batch-issues", result);
  const confirm = $("button[type=submit]", dialog);
  const cancelLabel = $("button[type=button] span", dialog);
  bindConfirmDialog($("#batch-generate"), dialog, async () => {
    const { submitted, complete, active, issues: failures } = await api(`/api/books/${work.book.id}/generate`, "POST");
    if (state.work !== work) return;
    scheduleBookProgress(work);
    const message = "新提交 {submitted} 章，已完成 {complete} 章，执行或排队中 {active} 章。";
    const counts = { submitted, complete, active };
    if (!failures.length) {
      dialog.close();
      toast(message, false, counts);
      return;
    }
    setMessage(heading, "批量生成结果");
    setMessage(cancelLabel, "关闭弹窗");
    description.hidden = true;
    confirm.hidden = true;
    dialog.setAttribute("aria-describedby", summary.id);
    issues.innerHTML = failures.map(({ chapter, title, error }) => `<li>
      <a href="#studio/${work.book.id}/${attr(chapter)}">${safe(title)}</a>
      <p class="muted" ${errorAttrs(error)}></p></li>`).join("");
    translate(issues);
    result.hidden = false;
    setMessage(summary, message, counts);
  }, {
    pending: "正在提交…",
    reset: () => {
      setMessage(heading, "批量生成章节？");
      setMessage(cancelLabel, "取消");
      description.hidden = false;
      confirm.hidden = false;
      result.hidden = true;
      issues.replaceChildren();
      dialog.setAttribute("aria-describedby", description.id);
    }
  });
  on(issues, e => {
    if (e.target.closest("a")) dialog.close();
  });
}

function bindDeleteDialog(trigger, dialog, remove, confirmLabel) {
  bindConfirmDialog(trigger, dialog, remove, { pending: "正在删除…", confirmLabel });
}

function bindConfirmDialog(trigger, dialog, execute, { pending, confirmLabel, reset }) {
  const cancel = $("button[type=button]", dialog);
  const confirm = $("button[type=submit]", dialog);
  const label = $("span", confirm);
  const initialLabel = label.dataset.i18n;
  const status = $("[role=alert]", dialog);
  on(trigger, () => {
    openSelectMenu?.close();
    status.hidden = true;
    reset?.();
    dialog.showModal();
  });
  on(cancel, () => dialog.close());
  on(dialog, e => { if (confirm.disabled) e.preventDefault(); }, "cancel");
  on($("form", dialog), async e => {
    e.preventDefault();
    if (!dialog.open || confirm.hidden || confirm.disabled) return;
    confirm.disabled = true;
    cancel.disabled = true;
    setMessage(label, pending);
    status.hidden = true;
    try {
      await execute();
    } catch (error) {
      setError(status, error);
      status.hidden = false;
    } finally {
      confirm.disabled = false;
      cancel.disabled = false;
      setMessage(label, confirmLabel?.() ?? initialLabel);
      if (dialog.open) (confirm.hidden ? cancel : confirm).focus({ preventScroll: true });
    }
  }, "submit");
}

async function showEngines(active) {
  const engines = await api("/api/engines");
  if (!active()) return;
  state.engines = engines;
  const preferred = state.engineId ?? state.settings.default_engine;
  const picked = state.engineId === "new" ? null : engines.find(engine => engine.id === preferred) ?? engines[0];
  const defaultEngine = Boolean(picked && picked.id === state.settings.default_engine);
  const deleteAction = `<button id="delete-engine" type="button" class="action-button danger">${actionLabel("trash", "删除引擎")}</button>`;
  const config = picked?.openai ?? { name: "OpenAI 兼容 TTS", base_url: "https://api.openai.com/v1", speed: true, instructions: false, response_format: true };
  setSettingsPage("engines", `<div class="engine-grid ${picked ? "has-preview" : ""}"><aside class="panel stack connections-panel"><div class="section-heading">
      ${panelHeading("wave", "已保存的引擎")}<button type="button" class="action-button soft" id="new-engine">${actionLabel("plus", "新建")}</button></div>
      <ul class="connection-list">${engines.map(engine => `<li><button data-engine="${engine.id}" aria-pressed="${engine.id === picked?.id}">${icon("wave")}
        <span class="connection-name"><span class="truncate">${safe(engine.provider.name)}</span><small class="truncate">${safe(new URL(engine.provider.request.url).host)}</small></span>
        ${engine.id === state.settings.default_engine ? '<small class="connection-state truncate" data-i18n>默认</small>' : ""}</button></li>`).join("")}</ul>
      ${engines.length ? "" : '<p class="muted" data-i18n>还没有语音引擎。</p>'}
      <div class="settings-path"><h3 data-i18n>数据目录</h3><code>${safe(state.dataDir)}</code></div>
    </aside><section class="panel stack" id="engine-detail">
      ${picked && !picked.openai ? `<div class="section-heading">${panelHeading("sliders", "连接设置")}${deleteAction}</div>
        <div><h3 class="draft-name truncate">${safe(picked.provider.name)}</h3><p class="muted" data-i18n>高级 Provider</p></div>
        <div class="settings-path"><h3 data-i18n>工作流地址</h3>${destinations(picked.provider).map(url => `<code class="url">${safe(url)}</code>`).join("")}</div>
        <div class="actions"><button class="action-button primary" id="edit-provider">${actionLabel("pencil", "编辑 Provider")}</button></div>` : `<form class="stack" id="engine-form">
        <div class="section-heading">${panelHeading("sliders", "连接设置")}${picked ? deleteAction : ""}</div>
        <div class="row-fields"><label data-i18n>配置名称<input name="name" required value="${attr(config.name)}" ${picked ? "" : `data-i18n-default="${attr(config.name)}"`}></label>
          <div class="read-only-field"><span data-i18n>协议</span><p class="field-value" data-i18n>OpenAI 兼容 TTS</p></div></div>
        <label data-i18n>API 根地址<input type="url" name="base_url" required value="${attr(config.base_url)}" placeholder="https://api.openai.com/v1"></label>
        <div id="engine-credentials" class="stack"></div>
        <div class="row-fields"><label data-i18n>模型<input name="model" required value="${attr(config.model)}" data-i18n-placeholder="服务商的模型 ID"></label>
          <label data-i18n>默认音色<input name="voice" required value="${attr(config.voice)}" data-i18n-placeholder="服务商的音色 ID"></label></div>
        <fieldset><legend data-i18n>此 API 支持的可调参数</legend>
          ${switchMarkup("engine-speed", "语速", config.speed)}${switchMarkup("engine-instructions", "朗读指令", config.instructions)}
          ${switchMarkup("engine-format", "音频格式", config.response_format)}</fieldset>
        <div class="actions form-actions"><button type="submit" class="action-button primary" id="save-engine">${actionLabel("check", "保存引擎")}</button></div></form>`}
    </section>
      ${picked ? `<section id="engine-preview" class="panel stack"><div class="section-heading">${panelHeading("headphones", "引擎试听")}
        ${defaultEngine ? '<span class="pill" data-i18n>默认引擎</span>' : `<button class="action-button" id="use-engine">${actionLabel("check", "设为默认引擎")}</button>`}</div>
        <label data-i18n>试听文本<textarea rows="3" id="engine-sample" data-i18n-default="${attr(SAMPLE)}">${safe(SAMPLE)}</textarea></label>
        <div id="engine-options" class="stack"></div>
        <div><button id="listen-engine" class="action-button soft">${actionLabel("wave", "生成试听")}</button></div>${wavePlayer("engine-audio")}</section>` : ""}
    </div>
    ${picked ? `<dialog class="delete-dialog" id="delete-engine-dialog" aria-labelledby="delete-engine-heading" aria-describedby="delete-engine-description">
      <form>
        <h2 id="delete-engine-heading" data-i18n>删除语音引擎？</h2>
        <div id="delete-engine-description" class="stack compact">
          <p ${messageAttrs("将删除「{name}」。已有任务和音频会保留。", { name: picked.provider.name })}></p>
          <p class="muted" data-i18n>使用此引擎的书稿和章节将恢复继承设置。</p>
          ${defaultEngine ? `<p class="muted" data-i18n>${engines.length > 1
            ? "删除后将自动选用其他可用的语音引擎。" : "删除后将清除默认语音引擎。"}</p>` : ""}
        </div>
        <p class="error" role="alert" hidden></p>
        <div class="dialog-actions"><button type="button" class="action-button" autofocus>${actionLabel("close", "取消")}</button>
          <button type="submit" class="action-button primary danger">${actionLabel("trash", "确认删除")}</button></div>
      </form>
    </dialog>` : ""}`);
  const deleteButton = $("#delete-engine");
  for (const button of $$("[data-engine]")) on(button, () => { state.engineId = button.dataset.engine; return route(); });
  click("#new-engine", () => { state.engineId = "new"; return route(); });
  if ($("#engine-form")) {
    const readTokens = tokensPanel($("#engine-credentials"), ["api_key"], picked?.credentials);
    on($("#engine-form"), async e => {
      e.preventDefault();
      const data = new FormData(e.currentTarget);
      const button = $("#save-engine");
      if (button.disabled) return;
      button.disabled = true;
      if (deleteButton) deleteButton.disabled = true;
      try {
        const engine = await api("/api/engines", "POST", {
          id: picked?.id ?? null,
          config: { name: data.get("name"), base_url: data.get("base_url"), model: data.get("model"), voice: data.get("voice"),
            speed: $("#engine-speed").checked, instructions: $("#engine-instructions").checked,
            response_format: $("#engine-format").checked },
          tokens: readTokens()
        });
        if (!active()) return;
        state.engineId = engine.id;
        await reloadSettings();
        if (active()) await route();
        toast("语音引擎已保存");
      } finally {
        button.disabled = false;
        if (deleteButton) deleteButton.disabled = false;
      }
    }, "submit");
  }
  if (picked) {
    const readOptions = optionsPanel($("#engine-options"), picked.provider.options, {}, Boolean(picked.openai));
    click("#listen-engine", async () => {
      const audio = await api(`/api/engines/${picked.id}/preview`, "POST",
        { text: $("#engine-sample").value, options: readOptions() });
      if (!active()) return;
      player($("#engine-audio"), audio.id);
      toast("试听音频已生成");
    });
    click("#use-engine", async () => {
      await settings({ default_engine: picked.id });
      if (active()) await route();
    });
    click("#edit-provider", async () => {
      const draft = await api(`/api/engines/${picked.id}/draft`, "POST");
      if (!active()) return;
      setDraft(draft, true);
      go("settings/advanced");
    });
    const dialog = $("#delete-engine-dialog");
    bindDeleteDialog(deleteButton, dialog, async () => {
      state.settings = await api(`/api/engines/${picked.id}`, "DELETE");
      theme();
      const refresh = active();
      if (refresh || state.engineId === picked.id) {
        state.engineId = state.settings.default_engine ?? engines.find(engine => engine.id !== picked.id)?.id ?? null;
      }
      dialog.close();
      if (refresh) {
        await route();
        ($("[data-engine][aria-pressed=true]") ?? $("#new-engine"))?.focus({ preventScroll: true });
      }
      toast("语音引擎已删除");
    });
  }
}

async function toggleAdvanced(switchInput, active) {
  const enabled = switchInput.checked;
  switchInput.checked = state.settings.advanced;
  switchInput.disabled = true;
  const workspaces = [$("#advanced-workspace"), $("#advanced-drafts")];
  if (!enabled) {
    openSelectMenu?.close();
    for (const workspace of workspaces) {
      workspace.inert = true;
      workspace.setAttribute("aria-disabled", "true");
    }
  }
  try {
    if (enabled) {
      const profiles = await api("/api/text/profiles");
      if (!active()) return;
      if (!profiles.some(profile => profile.verified)) {
        $("#text-required-dialog").showModal();
        return;
      }
    }
    await settings({ advanced: enabled });
    if (active()) await route();
  } finally {
    switchInput.disabled = false;
    if (state.settings.advanced) {
      for (const workspace of workspaces) {
        workspace.inert = false;
        workspace.removeAttribute("aria-disabled");
      }
    }
  }
}

function setDraft(draft, restoreMaterials) {
  const gen = state.gen;
  gen.draft = draft;
  gen.json = draft ? pretty(draft.provider) : "";
  gen.tab = draft ? "form" : "json";
  gen.previewInput = null;
  if (restoreMaterials && draft?.materials) {
    gen.documentation = draft.materials.documentation;
    gen.requirements = draft.materials.requirements;
  }
}

function workflowRequests(definition) {
  return [definition.request, ...(definition.prepare ?? []).map(stage => stage.request), definition.poll?.request,
    ...(definition.poll?.prepare_result ?? []).map(stage => stage.request), definition.poll?.result_request].filter(Boolean);
}

function workflowAuth(definition, requests) {
  const origin = request => new URL(request.url).origin.replace(/^ws(s?):/, "http$1:");
  const root = origin(definition.request);
  const rootOption = definition.request.subdomain?.["$option"];
  return requests.map(request => request.auth ?? (
    origin(request) === root && request.subdomain?.["$option"] === rootOption ? definition.auth : null
  )).filter(Boolean);
}

function destinations(definition, values = {}) {
  const requests = workflowRequests(definition);
  const origin = address => {
    try { return new URL(address).origin; } catch { return address; }
  };
  const origins = requests.map(request => {
    const name = request.subdomain?.["$option"];
    if (!name) return origin(request.url);
    const url = new URL(request.url);
    const value = values[name] ?? definition.options[name]?.default;
    const valid = typeof value === "string" && /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(value);
    const label = valid ? value.toLowerCase() : `{${name}}`;
    return `${url.protocol}//${label}.${url.host}`;
  });
  for (const auth of workflowAuth(definition, requests)) {
    if (auth.token_url) origins.push(origin(auth.token_url));
    if (auth.kind === "google_service_account") origins.push("https://oauth2.googleapis.com");
  }
  return [...new Set(origins)];
}

function aliases(definition) {
  const auth = workflowAuth(definition, workflowRequests(definition));
  const fields = ["credential_ref", "access_key_ref", "secret_id_ref", "token_ref", "api_key_ref"];
  return [...new Set(auth.flatMap(item => fields.map(field => item[field])).filter(Boolean))].sort();
}

function draftProtocol(definition) {
  const transport = { http: "同步 HTTP", async: "异步 HTTP", sse: "SSE", websocket: "WebSocket",
    json_lines: "JSON Lines", json_stream: "JSON 流" }[definition.transport];
  const audio = { raw: "音频字节", base64: "Base64 音频", hex: "十六进制音频", url: "音频下载", zip_url: "ZIP 下载" }[definition.response.audio.decode];
  const limit = definition.input_limit;
  const unit = { character: "字符", utf8_bytes: "UTF-8 字节", minimax_chinese: "加权字符" }[limit.unit];
  const measure = limit.measure === "rendered_body" ? "本地请求正文上限 {count}" : "本地分段上限 {count}";
  return `${[transport, audio].filter(Boolean).map(label => message(label)).join(" · ")} ·
    ${message(measure, { count: limit.max_exclusive - 1 })} ${message(unit)}`;
}

async function showGenerator(active) {
  const enabled = state.settings.advanced;
  const [drafts, profiles, engines] = await Promise.all([
    enabled ? api("/api/drafts") : [],
    api("/api/text/profiles"),
    enabled ? api("/api/engines") : []
  ]);
  if (!active()) return;
  const gen = state.gen;
  const currentDraft = enabled && gen.draft ? drafts.find(draft => draft.id === gen.draft.id) : null;
  if (enabled && gen.draft && !currentDraft) {
    setDraft(null, false);
  } else if (currentDraft && currentDraft.revision !== gen.draft.revision && gen.json === pretty(gen.draft.provider)) {
    const tab = gen.tab;
    setDraft(currentDraft, false);
    gen.tab = tab;
  }
  const draft = gen.draft;
  const stale = Boolean(currentDraft && currentDraft.revision !== draft.revision);
  const requests = draft ? workflowRequests(draft.provider) : [];
  const subdomains = new Set(requests.map(request => request.subdomain?.["$option"]).filter(Boolean));
  const testedOptions = draft?.tested?.provider.options;
  const savedSubdomains = Object.fromEntries([...subdomains].flatMap(name =>
    testedOptions?.[name]?.default == null ? [] : [[name, testedOptions[name].default]]));
  const verifiedProfiles = profiles.filter(profile => profile.verified);
  const profile = verifiedProfiles.find(item => item.id === state.settings.text_profile);
  const originalJson = draft ? pretty(draft.provider) : "";
  const edited = Boolean(draft && gen.json !== originalJson);
  const showForm = Boolean(draft && gen.tab !== "json");
  const disabled = enabled ? "" : 'inert aria-disabled="true"';
  const configureText = `<a class="button action-button soft" href="#settings/text">${actionLabel("sliders", "配置文本 API")}</a>`;
  setSettingsPage("advanced", `<div class="generator-grid">
      <section class="panel stack generator-panel"><div class="section-heading generator-heading">${panelHeading("file", "Provider 生成器")}
        ${switchMarkup("advanced", "高级模式", enabled)}</div>
      <div class="stack" id="advanced-workspace" ${disabled}>
        ${profile ? "" : `<div class="section-heading"><p data-i18n>请先配置文本 API</p>
          ${enabled ? "" : configureText}</div>`}
        <label data-i18n>厂商资料<textarea id="documentation" rows="11" data-i18n-placeholder="粘贴地址、请求结构和音频响应示例">${safe(gen.documentation)}</textarea></label>
        <label data-i18n>希望开放的设置<textarea id="requirements" rows="4" data-i18n-placeholder="例如固定音色和语速，只开放音调">${safe(gen.requirements)}</textarea></label>
        ${enabled ? `<div class="generator-connection"><label data-i18n>生成器使用的文本 API
          <select id="generator-text-api" ${profile ? "" : "disabled"}>${verifiedProfiles.map(({ id, settings: config }) =>
            `<option value="${id}" ${profile?.id === id ? "selected" : ""}>${safe(config.name)} · ${safe(config.model)}</option>`).join("")}</select></label>
          ${configureText}</div>` : ""}
        <div class="actions generator-actions"><button id="generate-provider" class="action-button soft" ${profile ? "" : "disabled"}>${actionLabel("sparkle", draft ? "重新生成草稿" : "生成草稿")}</button>
          <p id="generation-result" class="muted" aria-live="polite"></p></div>
      </div></section>
      <section class="panel stack" id="advanced-drafts" ${disabled}><div class="section-heading">
        ${panelHeading("sparkle", "Provider 草稿")}
        <div class="actions draft-actions">
          <button type="button" class="action-button danger" id="delete-draft" ${enabled && draft && !stale ? "" : "disabled"}>${actionLabel("trash", "删除草稿")}</button>
          <button type="button" class="action-button soft" id="new-draft">${actionLabel("plus", "新草稿")}</button>
        </div></div>
        <label data-i18n>已保存草稿<select id="draft-list" data-empty-text="暂无草稿"><option value="" hidden data-i18n>选择草稿</option>${drafts.map(item => `<option value="${item.id}" ${item.id === draft?.id ? "selected" : ""}>${safe(item.provider.name)}</option>`).join("")}</select></label>
        ${stale ? `<div class="section-heading"><p role="status" data-i18n>草稿已修改，请重新加载</p>
          <button type="button" class="action-button" id="reload-draft">${actionLabel("refresh", "重新加载草稿")}</button></div>` : ""}
        ${draft ? `<div class="section-heading"><div><h3 class="draft-name truncate">${safe(draft.provider.name)}</h3>
          <p class="muted">${draftProtocol(draft.provider)}</p></div>
          <small class="ok" id="draft-validation" ${edited ? "hidden" : ""} data-i18n>结构校验通过</small></div>
          <div class="draft-tabs" role="tablist" data-i18n-aria-label="草稿视图">
            ${[["form", "配置表单", showForm], ["json", "工作流 JSON", !showForm]].map(([id, label, selected]) =>
              `<button type="button" role="tab" id="draft-tab-${id}" data-draft-tab="${id}" aria-controls="draft-${id}"
                aria-selected="${selected}" tabindex="${selected ? 0 : -1}" data-i18n>${label}</button>`).join("")}
          </div>
          <section class="stack" id="draft-form" role="tabpanel" aria-labelledby="draft-tab-form" ${showForm ? "" : "hidden"}>
          <p class="muted" id="draft-unsaved" ${edited && !stale ? "" : "hidden"} data-i18n>请先校验并保存修改后的工作流 JSON。</p>
          ${subdomains.size ? '<p class="muted" id="draft-host-unsaved" hidden data-i18n>子域名已修改，请重新试听后启用。</p>' : ""}
          <div id="draft-credentials" class="stack"></div>
          <div class="stack"><h3 data-i18n>制作台可调参数</h3><div id="draft-options" class="stack compact"></div></div>
          ${subdomains.size ? '<div class="settings-path"><h3 data-i18n>工作流地址</h3><div id="draft-addresses"></div></div>' : ""}
          <label data-i18n>试听文本<input id="draft-sample" value="${attr(gen.previewInput?.text ?? SAMPLE)}"
            ${gen.previewInput ? "" : `data-i18n-default="${attr(SAMPLE)}"`}></label>
          ${draft.preview ? `<p class="ok" data-i18n>短句试听通过</p>${wavePlayer("draft-audio", draft.preview.id)}` : ""}
          <div class="actions"><button class="action-button soft" id="preview-draft" ${edited || stale ? "disabled" : ""}>${actionLabel("headphones", draft.preview ? "再次试听" : "试听草稿")}</button>
            <button class="action-button primary" id="enable-draft" ${draft.tested && !edited && !stale ? "" : "disabled"}>${actionLabel("check", "保存并启用")}</button></div>
          </section>` : ""}
        <section class="stack" id="draft-json" ${draft ? 'role="tabpanel" aria-labelledby="draft-tab-json"' : ""} ${showForm ? "hidden" : ""}>
          <label data-i18n>工作流 JSON<textarea id="provider-json" class="mono" rows="10" data-i18n-placeholder="生成草稿，或粘贴 Provider JSON">${safe(gen.json)}</textarea></label>
          ${draft ? `<div class="settings-path"><h3 data-i18n>工作流地址</h3>${destinations(draft.provider).map(url => `<code class="url">${safe(url)}</code>`).join("")}</div>` : ""}
          <div class="actions"><button class="action-button" id="save-draft" ${stale ? "disabled" : ""}>${actionLabel("check", "校验并保存草稿")}</button>
            ${draft ? `<button class="action-button" id="download-provider">${actionLabel("download", "导出 JSON")}</button>` : ""}</div>
        </section>
      </section>
    </div>
    ${enabled && draft ? `<dialog class="delete-dialog" id="delete-draft-dialog" aria-labelledby="delete-draft-heading" aria-describedby="delete-draft-description">
      <form>
        <h2 id="delete-draft-heading" data-i18n>删除草稿？</h2>
        <p id="delete-draft-description" ${messageAttrs("将删除草稿「{name}」。此操作无法撤销。", { name: draft.provider.name })}></p>
        <p class="error" role="alert" hidden></p>
        <div class="dialog-actions"><button type="button" class="action-button" autofocus>${actionLabel("close", "取消")}</button>
          <button type="submit" class="action-button primary danger">${actionLabel("trash", "确认删除")}</button></div>
      </form>
    </dialog>` : ""}`);
  const modeSwitch = $("#advanced");
  on(modeSwitch, e => toggleAdvanced(e.currentTarget, active), "change");
  if (!enabled) return;
  for (const name of ["documentation", "requirements"]) {
    on($("#" + name), e => { gen[name] = e.target.value; }, "input");
  }
  on($("#provider-json"), e => {
    gen.json = e.target.value;
  }, "input");
  on($("#draft-list"), async e => {
    setDraft(drafts.find(item => item.id === e.target.value) ?? null, true);
    await route();
    ($("#draft-list-trigger") ?? $("#draft-list"))?.focus({ preventScroll: true });
  }, "change");
  click("#new-draft", () => { setDraft(null, false); return route(); });
  click("#reload-draft", async () => {
    if (gen.json !== originalJson && !confirm(t("放弃未保存的工作流修改？"))) return;
    setDraft(currentDraft, false);
    await route();
    ($("#draft-list-trigger") ?? $("#draft-list"))?.focus({ preventScroll: true });
  });
  const deleteButton = $("#delete-draft");
  let pendingDraftChanges = 0;
  function lockDraftDeletion(locked) {
    pendingDraftChanges += locked ? 1 : -1;
    deleteButton.disabled = !draft || stale || pendingDraftChanges > 0;
  }
  const picker = $("#generator-text-api");
  const pickerTrigger = $("#generator-text-api-trigger");
  const generate = $("#generate-provider");
  function lockPicker(locked) {
    picker.disabled = locked || !profile;
    if (pickerTrigger) pickerTrigger.disabled = picker.disabled;
  }
  on(picker, async e => {
    const next = e.target.value;
    lockPicker(true);
    generate.disabled = true;
    modeSwitch.disabled = true;
    try {
      await settings({ text_profile: next });
    } finally {
      picker.value = state.settings.text_profile ?? "";
      picker.dispatchEvent(new Event("input", { bubbles: true }));
      lockPicker(false);
      generate.disabled = !picker.value;
      modeSwitch.disabled = false;
      if (active()) pickerTrigger?.focus({ preventScroll: true });
    }
  }, "change");
  click("#generate-provider", async () => {
    const status = $("#generation-result");
    setMessage(status, "文本 API 正在生成…");
    lockPicker(true);
    lockDraftDeletion(true);
    try {
      const result = await api("/api/text/generate", "POST", {
        documentation: gen.documentation, requirements: gen.requirements, language: getLanguage()
      });
      if (!active()) return;
      if (result.status === "ready") {
        setDraft(result.draft, false);
        await route();
        toast("已生成并保存草稿");
      } else if (result.status === "needs_more_information") {
        setMessage(status, "请补充 {details}", { details: result.missing });
      } else {
        setMessage(status, "当前版本缺少 {details}", { details: result.capabilities });
      }
    } catch (error) {
      setError(status, error);
      throw error;
    } finally {
      lockPicker(false);
      lockDraftDeletion(false);
    }
  });
  click("#save-draft", async () => {
    const source = gen.json;
    const value = readJSON(source, { message: "工作流" });
    lockDraftDeletion(true);
    try {
      const saved = await api("/api/drafts", "POST", {
        id: draft?.id ?? null, revision: draft?.revision ?? null, provider: value,
        materials: { documentation: gen.documentation, requirements: gen.requirements }
      });
      if (!active()) return;
      const newer = gen.json;
      setDraft(saved, false);
      if (newer !== source) {
        gen.json = newer;
        gen.tab = "json";
      }
      await route();
      toast("Provider 草稿已保存");
    } finally {
      lockDraftDeletion(false);
    }
  });
  if (draft) {
    const dialog = $("#delete-draft-dialog");
    bindDeleteDialog(deleteButton, dialog, async () => {
      try {
        await api(`/api/drafts/${draft.id}`, "DELETE", draft.revision);
      } catch (error) {
        if (!active() || error.message !== "草稿已修改，请重新加载") throw error;
        dialog.close();
        await route();
        const deleteCurrent = $("#delete-draft:not(:disabled)");
        ($("#reload-draft") ?? deleteCurrent ?? $("#new-draft"))?.focus({ preventScroll: true });
        if (deleteCurrent) toast("草稿已更新，请重新确认删除。");
        return;
      }
      if (gen.draft?.revision === draft.revision) setDraft(null, false);
      dialog.close();
      if (active()) {
        await route();
        $("#new-draft")?.focus({ preventScroll: true });
      }
      toast("草稿已删除");
    });
    const tabs = $$("[data-draft-tab]");
    function showTab(tab) {
      gen.tab = tab.dataset.draftTab;
      for (const button of tabs) {
        const selected = button === tab;
        button.setAttribute("aria-selected", String(selected));
        button.tabIndex = selected ? 0 : -1;
        document.getElementById(button.getAttribute("aria-controls")).hidden = !selected;
      }
    }
    for (const [index, tab] of tabs.entries()) {
      on(tab, () => showTab(tab));
      on(tab, e => {
        const next = { Home: 0, End: tabs.length - 1, ArrowLeft: 1 - index, ArrowRight: 1 - index }[e.key];
        if (next === undefined) return;
        e.preventDefault();
        showTab(tabs[next]);
        tabs[next].focus();
      }, "keydown");
    }
    const draftOptions = $("#draft-options");
    const readOptions = optionsPanel(draftOptions, draft.provider.options, {
      ...savedSubdomains, ...gen.previewInput?.options,
    });
    let draftActionPending = false;
    function refreshDraftForm() {
      const pending = gen.json !== originalJson;
      let changedHost = false;
      if (subdomains.size) {
        const selected = readOptions(false, subdomains);
        changedHost = Boolean(draft.tested) && [...subdomains].some(name =>
          (selected[name] ?? draft.provider.options[name]?.default) !== savedSubdomains[name]);
        $("#draft-host-unsaved").hidden = pending || !changedHost;
        $("#draft-addresses").replaceChildren(...destinations(draft.provider, selected).map(address => {
          const code = document.createElement("code");
          code.className = "url";
          code.textContent = address;
          return code;
        }));
      }
      $("#draft-validation").hidden = pending;
      $("#draft-unsaved").hidden = !pending || stale;
      $("#preview-draft").disabled = pending || stale || draftActionPending;
      $("#enable-draft").disabled = pending || stale || changedHost || draftActionPending || !draft.tested;
    }
    on($("#provider-json"), refreshDraftForm, "input");
    if (subdomains.size) {
      on(draftOptions, refreshDraftForm, "input");
      on(draftOptions, refreshDraftForm, "change");
    }
    refreshDraftForm();
    const boundEngine = draft.tested ?? engines.find(engine => engine.id === draft.id);
    const readTokens = tokensPanel($("#draft-credentials"), aliases(draft.provider), boundEngine?.credentials);
    on($("#preview-draft"), async () => {
      if (gen.json !== originalJson) throw new Error("请先校验并保存你修改的草稿");
      const preview = { text: $("#draft-sample").value, options: readOptions() };
      const tokens = readTokens();
      draftActionPending = true;
      refreshDraftForm();
      lockDraftDeletion(true);
      try {
        const saved = await api(`/api/drafts/${draft.id}/preview`, "POST", {
          revision: draft.revision, tokens, preview
        });
        if (!active()) return;
        const newer = gen.json;
        setDraft(saved, false);
        gen.previewInput = preview;
        if (newer !== originalJson) {
          gen.json = newer;
          gen.tab = "json";
        }
        await route();
        toast("试听通过，可以启用这个版本");
      } finally {
        lockDraftDeletion(false);
        draftActionPending = false;
        if (active()) refreshDraftForm();
      }
    });
    on($("#enable-draft"), async () => {
      if (gen.json !== originalJson) throw new Error("请先保存并重新试听");
      draftActionPending = true;
      refreshDraftForm();
      lockDraftDeletion(true);
      try {
        const engine = await api(`/api/drafts/${draft.id}/enable`, "POST", draft.revision);
        state.engineId = engine.id;
        toast("Provider 已启用");
        if (active()) go("settings/engines");
      } finally {
        lockDraftDeletion(false);
        draftActionPending = false;
        if (active()) refreshDraftForm();
      }
    });
    click("#download-provider", () => {
      const blob = new Blob([originalJson + "\n"], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = "tts-provider.json";
      anchor.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    });
  }
}

async function showText(active) {
  const [profiles, presets] = await Promise.all([api("/api/text/profiles"), api("/api/text/presets")]);
  if (!active()) return;
  const preferred = state.textId ?? state.settings.text_profile;
  const picked = state.textId === "new" ? null : profiles.find(item => item.id === preferred) ?? profiles[0];
  const values = picked?.settings ?? { preset: "openai-compatible", timeout_seconds: 90 };
  let deleteEffect = "";
  if (picked?.id && picked.id === state.settings.text_profile) {
    if (profiles.some(profile => profile.id !== picked.id && profile.verified)) {
      deleteEffect = "删除后将自动选用其他可用的文本连接。";
    } else if (state.settings.advanced) {
      deleteEffect = "没有其他可用连接，删除后高级模式将关闭。";
    }
  }
  setSettingsPage("text", `<div class="split-grid">
    <aside class="panel stack connections-panel"><div class="section-heading">${panelHeading("brackets", "文本连接")}
      <button class="action-button soft" id="new-text">${actionLabel("plus", "新建")}</button></div>
      <ul class="connection-list">${profiles.map(profile => `<li><button data-text="${profile.id}" aria-pressed="${profile.id === picked?.id}">
        ${icon("brackets")}<span class="connection-name"><span class="truncate">${safe(profile.settings.name)}</span><small class="truncate">${safe(profile.settings.model)}</small></span>
        ${profile.id === state.settings.text_profile ? '<small class="connection-state truncate" data-i18n>使用中</small>' : profile.verified ? "" : '<small class="connection-state truncate" data-i18n>待验证</small>'}</button></li>`).join("")}</ul>
      ${profiles.length ? "" : '<p class="muted" data-i18n>还没有文本 API 连接。</p>'}
    </aside>
    <form id="text-form" class="panel stack">
      <div class="section-heading">${panelHeading("sliders", picked ? "编辑文本连接" : "配置文本连接")}
        ${state.enableAfterText ? `<a class="button action-button" href="#settings/advanced">${actionLabel("left", "返回高级语音引擎")}</a>` : ""}</div>
      <label data-i18n>连接名称<input name="name" required value="${attr(values.name)}"></label>
      <div class="row-fields"><label data-i18n>文本协议<select name="preset">${presets.map(preset =>
        `<option value="${preset.id}" ${values.preset === preset.id ? "selected" : ""} data-i18n>${safe(preset.label)}</option>`).join("")}</select></label>
        <label data-i18n>模型或部署名称<input name="model" required value="${attr(values.model)}"></label></div>
      <div class="row-fields"><label data-i18n>API 根地址<input name="base_url" type="url" value="${attr(values.base_url)}"></label>
        <label data-i18n>端点路径或完整 URL<input name="endpoint" value="${attr(values.endpoint)}"></label></div>
      <div class="row-fields" id="vertex-fields"><label data-i18n>Google Cloud 项目<input name="project" value="${attr(values.project)}"></label>
        <label data-i18n>区域<input name="location" value="${attr(values.location)}"></label></div>
      <div><small data-i18n>最终请求地址</small><code class="url" id="resolved-endpoint" data-i18n>填写模型和地址后显示</code></div>
      <div id="text-credentials" class="stack"></div>
      <details><summary data-i18n>请求选项</summary><div class="stack">
        ${switchMarkup("text-stream", "流式响应", values.stream)}
        <label data-i18n>超时（秒）<input name="timeout_seconds" type="number" min="5" max="300" required value="${values.timeout_seconds}"></label>
        <label data-i18n>额外请求头（JSON）<textarea name="headers" class="mono" rows="3" placeholder='{"X-Custom-Key":{"$credential":"custom_key"}}'>${safe(values.headers ? pretty(values.headers) : "")}</textarea></label>
        <label data-i18n>额外请求参数（JSON）<textarea name="parameters" class="mono" rows="3">${safe(values.parameters ? pretty(values.parameters) : "")}</textarea></label>
      </div></details>
      <div class="actions form-actions"><button type="button" class="action-button soft" id="test-text">${actionLabel("link", "测试连接")}</button>
        <button type="submit" class="action-button primary" id="save-text-api">${actionLabel("check", "保存并选用")}</button>
        ${picked ? `<button type="button" class="action-button danger" id="delete-text-connection">${actionLabel("trash", "删除连接")}</button>` : ""}</div>
      <p id="text-status" aria-live="polite"></p>
    </form></div>
    ${picked ? `<dialog class="delete-dialog" id="delete-text-dialog" aria-labelledby="delete-text-heading" aria-describedby="delete-text-description">
      <form>
        <h2 id="delete-text-heading" data-i18n>删除文本连接？</h2>
        <div id="delete-text-description" class="stack compact">
          <p ${messageAttrs("将删除「{name}」及其保存的 Token。此操作无法撤销。", { name: picked.settings.name })}></p>
          ${deleteEffect ? `<p class="muted" data-i18n>${deleteEffect}</p>` : ""}
        </div>
        <p class="error" id="delete-text-error" role="alert" hidden></p>
        <div class="dialog-actions"><button type="button" class="action-button" id="cancel-text-delete" autofocus>${actionLabel("close", "取消")}</button>
          <button type="submit" class="action-button primary danger" id="confirm-text-delete">${actionLabel("trash", "确认删除")}</button></div>
      </form>
    </dialog>` : ""}`);
  const form = $("#text-form");
  const info = $("#resolved-endpoint");
  const deleteButton = $("#delete-text-connection");
  let names = "";
  let readTokens;
  let timer;
  let addressRequest = 0;

  function readSettings() {
    const data = new FormData(form);
    const text = key => String(data.get(key) ?? "").trim();
    return {
      name: text("name"), preset: text("preset"), model: text("model"), base_url: text("base_url"),
      endpoint: text("endpoint"), project: text("project"), location: text("location"),
      stream: $("#text-stream", form).checked, timeout_seconds: Number(text("timeout_seconds")),
      headers: readJSON(text("headers"), { message: "额外请求头" }, {}),
      parameters: readJSON(text("parameters"), { message: "额外请求参数" }, {})
    };
  }

  function bindTokens(settings) {
    const extra = Object.values(settings.headers ?? {}).map(header => header?.["$credential"])
      .filter(name => typeof name === "string" && /^[a-z0-9_-]+$/i.test(name));
    const keys = [...new Set(["api_key", ...extra])].sort();
    const fingerprint = keys.join(",");
    if (names !== fingerprint) {
      names = fingerprint;
      readTokens = tokensPanel($("#text-credentials", form), keys, picked?.credentials);
    }
  }

  function selectPreset() {
    const preset = presets.find(preset => preset.id === form.elements.preset.value);
    const base = form.elements.base_url;
    if (preset.base) {
      delete base.dataset.i18nPlaceholder;
      base.placeholder = preset.base;
    } else {
      base.dataset.i18nPlaceholder = "填写服务商 API 地址";
      translate(base);
    }
    form.elements.endpoint.placeholder = preset.path;
    $("#vertex-fields").hidden = preset.id !== "vertex";
  }

  async function endpoint() {
    const request = ++addressRequest;
    try {
      const settings = readSettings();
      bindTokens(settings);
      if (!settings.model && !settings.base_url && !settings.endpoint && settings.preset === "openai-compatible") {
        setMessage(info, "填写模型和地址后显示");
        return;
      }
      const result = await api("/api/text/endpoint", "POST", settings);
      if (addressRequest === request && active()) {
        info.removeAttribute("data-i18n");
        info.textContent = result.url;
      }
    } catch (error) {
      if (addressRequest === request && active()) setError(info, error);
    }
  }

  function payload() {
    const settings = readSettings();
    bindTokens(settings);
    return { id: picked?.id ?? null, settings, tokens: readTokens() };
  }

  selectPreset();
  void endpoint();
  on(form.elements.preset, () => {
    selectPreset();
    names = "";
    void endpoint();
  }, "change");
  on(form, e => {
    if (!e.target.name && e.target.id !== "text-stream") return;
    clearTimeout(timer);
    timer = setTimeout(endpoint, 190);
  }, "input");
  for (const button of $$("[data-text]")) on(button, () => { state.textId = button.dataset.text; return route(); });
  click("#new-text", () => { state.textId = "new"; return route(); });
  click("#test-text", async () => {
    if (!form.reportValidity()) return;
    const status = $("#text-status");
    status.className = "muted";
    setMessage(status, "正在验证认证、模型和 JSON 输出…");
    try {
      await api("/api/text/test", "POST", payload());
      status.className = "ok";
      setMessage(status, "连接测试通过");
    } catch (error) {
      status.className = "error";
      setError(status, error);
    } finally {
      if (picked && active()) await reloadSettings();
    }
  });
  on(form, async e => {
    e.preventDefault();
    const button = $("#save-text-api");
    const status = $("#text-status");
    if (button.disabled) return;
    button.disabled = true;
    if (deleteButton) deleteButton.disabled = true;
    status.className = "muted";
    setMessage(status, "正在保存并验证连接…");
    try {
      const saved = await api("/api/text/profiles", "POST", payload());
      if (!active()) return;
      state.textId = saved.id;
      await reloadSettings();
      if (!active()) return;
      if (saved.verified && state.enableAfterText) {
        await settings({ advanced: true, text_profile: saved.id });
        go("settings/advanced");
        toast("连接已保存，高级模式已启用");
        return;
      }
      await route();
      if (!$("#text-status")) return;
      const currentStatus = $("#text-status");
      currentStatus.className = saved.verified ? "ok" : "error";
      setMessage(currentStatus, saved.verified ? "连接测试通过，已保存并选用" : "已保存。连接测试失败，{error}",
        { error: saved.connection_error });
    } catch (error) {
      status.className = "error";
      setError(status, error);
    } finally {
      button.disabled = false;
      if (deleteButton) deleteButton.disabled = false;
    }
  }, "submit");
  if (deleteButton) {
    const dialog = $("#delete-text-dialog");
    bindDeleteDialog(deleteButton, dialog, async () => {
      const wasAdvanced = state.settings.advanced;
      state.settings = await api(`/api/text/profiles/${picked.id}`, "DELETE");
      theme();
      const refresh = active();
      if (refresh || state.textId === picked.id) state.textId = null;
      dialog.close();
      if (refresh) {
        await route();
        ($("[data-text][aria-pressed=true]") ?? $("#new-text"))?.focus({ preventScroll: true });
      }
      toast(wasAdvanced && !state.settings.advanced ? "连接已删除，高级模式已关闭" : "连接已删除");
    });
  }
}

function initializeForms() {
  bindOverflowTooltip();
  const language = $("#ui-language");
  language.value = getLanguage();
  document.documentElement.lang = language.value;
  translate(document);
  enhanceSelects($(".header-controls"));
  on(language, () => {
    hideOverflowTooltip();
    setLanguage(language.value);
    translate(document);
    theme();
    for (const select of $$(".select-field > select")) select.dispatchEvent(new Event("localechange"));
    openSelectMenu?.place();
  }, "change");
  on($("#configure-text-api"), () => {
    state.enableAfterText = true;
    state.textId = null;
    $("#text-required-dialog").close();
    go("settings/text");
  });
  on($("#theme"), () => {
    const themes = ["system", "light", "dark"];
    return settings({ theme: themes[(themes.indexOf(state.settings.theme) + 1) % themes.length] });
  });
  const form = $("#import-form");
  const dialog = $("#import-dialog");
  const fileInput = $("#book-file");
  const chooseFile = $("#choose-book-file");
  const fileName = $("#book-file-name");
  const submitButton = $("button[type=submit]", form);
  let originalFile = null;
  let reading = false;
  on(chooseFile, () => { if (!reading && !submitButton.disabled) fileInput.click(); });
  for (const button of $$("[data-close]", dialog)) on(button, () => dialog.close());
  on(fileInput, async () => {
    const file = fileInput.files[0];
    if (!file) return;
    fileInput.value = "";
    if (file.size > 30 * 1024 * 1024) throw new Error("TXT 文件须小于 30 MiB");
    reading = true;
    submitButton.disabled = true;
    form.elements.text.readOnly = true;
    try {
      const bytes = await file.arrayBuffer();
      originalFile = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
      form.elements.text.value = originalFile;
      if (!form.elements.title.value) form.elements.title.value = file.name.replace(/\.txt$/i, "");
      fileName.removeAttribute("data-i18n");
      fileName.textContent = file.name;
      setMessage($("span", chooseFile), "更换文件");
    } catch {
      throw new Error("文件无法读取，请另存为 UTF-8 TXT");
    } finally {
      reading = false;
      submitButton.disabled = false;
      form.elements.text.readOnly = false;
    }
  }, "change");
  on(form.elements.text, () => { originalFile = null; }, "input");
  on(form, async e => {
    e.preventDefault();
    if (submitButton.disabled) return;
    submitButton.disabled = true;
    try {
      const data = new FormData(form);
      const book = await api("/api/books", "POST", {
        title: data.get("title"), text: originalFile ?? data.get("text"), language: getLanguage()
      });
      originalFile = null;
      form.reset();
      setMessage(fileName, "未选择文件");
      setMessage($("span", chooseFile), "选择 TXT 文件");
      dialog.close();
      toast("书稿已导入");
      go(`studio/${book.id}`);
    } finally {
      submitButton.disabled = false;
    }
  }, "submit");
}

async function start() {
  initializeForms();
  await reloadSettings();
  let previousHash = location.hash;
  window.addEventListener("hashchange", () => {
    if (state.work?.dirty && !confirm(t("放弃未保存的正文修改？"))) {
      history.replaceState(history.state, "", location.pathname + location.search + previousHash);
      return;
    }
    previousHash = location.hash;
    void route();
  });
  window.addEventListener("beforeunload", event => {
    if (state.work?.dirty) event.preventDefault();
  });
  await route();
  const events = new EventSource("/api/events");
  events.addEventListener("jobs", () => {
    const work = state.work;
    if (!work || work.deleting) return;
    void updateJob(work).catch(toastError);
    scheduleBookProgress(work);
  });
}

start().catch(error => {
  setPage(`<section class="panel empty"><h1 data-i18n>无法连接本机服务</h1><p class="error" ${errorAttrs(error)}></p></section>`);
});

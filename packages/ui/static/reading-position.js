(() => {
  const STORAGE_KEY = "ui:reading-positions";
  const MAX_ARTICLES = 200;
  const SAVE_DELAY_MS = 250;
  const GAP_EM = 4;
  const ANCHORS =
    "h1, h2, h3, h4, h5, h6, p, li, dt, dd, pre, blockquote, figure, figcaption, img, table, tr, hr, div, section, aside, details";

  const article = document.querySelector("article[data-remember-position]");
  if (!article) {
    return;
  }
  const path = location.pathname;

  const storage = () => {
    try {
      return window.localStorage;
    } catch {
      return null;
    }
  };

  const isEntry = (entry) =>
    Array.isArray(entry) &&
    entry.length === 4 &&
    typeof entry[0] === "string" &&
    Number.isInteger(entry[1]) &&
    Number.isInteger(entry[2]) &&
    entry[1] >= 0 &&
    entry[1] < entry[2] &&
    typeof entry[3] === "number" &&
    entry[3] >= 0 &&
    entry[3] <= 1;

  const readEntries = () => {
    try {
      const entries = JSON.parse(storage()?.getItem(STORAGE_KEY) ?? "[]");
      return Array.isArray(entries) ? entries.filter(isEntry) : [];
    } catch {
      return [];
    }
  };

  const writeEntries = (entries) => {
    try {
      storage()?.setItem(STORAGE_KEY, JSON.stringify(entries));
    } catch {
      return;
    }
  };

  const othersThan = (entries) => entries.filter((entry) => entry[0] !== path);

  const remember = (position) => {
    const entries = othersThan(readEntries());
    writeEntries([[path, ...position], ...entries].slice(0, MAX_ARTICLES));
  };

  const forget = () => {
    const entries = readEntries();
    const kept = othersThan(entries);
    if (kept.length !== entries.length) {
      writeEntries(kept);
    }
  };

  const anchors = () => [article, ...article.querySelectorAll(ANCHORS)];

  const isMeasurable = (element) =>
    element.getClientRects().length > 0 && !element.closest("[popover]");

  const isNearTop = (box, gap) =>
    (box.top <= 0 && box.bottom > 0) || (box.bottom <= 0 && box.bottom >= -gap);

  const currentPosition = () => {
    const candidates = anchors();
    const gap = GAP_EM * parseFloat(getComputedStyle(article).fontSize);
    for (let index = candidates.length - 1; index >= 0; index -= 1) {
      const element = candidates[index];
      if (!isMeasurable(element)) {
        continue;
      }
      const box = element.getBoundingClientRect();
      if (isNearTop(box, gap)) {
        const fraction = box.bottom <= 0 ? 1 : -box.top / box.height;
        return [index, candidates.length, Math.round(fraction * 10000) / 10000];
      }
    }
    return null;
  };

  const reachedEnd = () => article.getBoundingClientRect().bottom <= window.innerHeight;

  let finished = false;
  let pendingSave = 0;

  const save = () => {
    finished ||= reachedEnd();
    const position = finished ? null : currentPosition();
    if (position) {
      remember(position);
      return;
    }
    forget();
  };

  const scheduleSave = () => {
    clearTimeout(pendingSave);
    pendingSave = setTimeout(save, SAVE_DELAY_MS);
  };

  const isFreshVisit = () => {
    const [navigation] = performance.getEntriesByType("navigation");
    return navigation?.type === "navigate" && location.hash === "" && window.scrollY === 0;
  };

  const restore = () => {
    const entry = readEntries().find((candidate) => candidate[0] === path);
    if (!entry) {
      return;
    }
    const [, index, count, fraction] = entry;
    const candidates = anchors();
    if (candidates.length !== count || !isMeasurable(candidates[index])) {
      forget();
      return;
    }
    const box = candidates[index].getBoundingClientRect();
    window.scrollTo({ top: window.scrollY + box.top + fraction * box.height, behavior: "auto" });
  };

  if (isFreshVisit()) {
    restore();
  }
  window.addEventListener("scroll", scheduleSave, { passive: true });
  window.addEventListener("pagehide", () => {
    clearTimeout(pendingSave);
    if (finished || reachedEnd()) {
      forget();
    }
  });
})();

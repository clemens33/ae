// ae web: the orchestrator chat in a browser tab. Every server string is
// rendered as a Preact text child, never as markup. Network calls go through
// the one wrapper below, to this origin's /api/ routes.
import { h, render } from "./preact.mjs";
import { useState, useEffect, useLayoutEffect, useRef, useCallback } from "./hooks.mjs";
import htm from "./htm.mjs";

const html = htm.bind(h);
const KEY = "ae-web-session";
const VISIBLE_MS = 2000;
const HIDDEN_MS = 30000;
// A topic card read with no answer this long is a failed read.
const READ_MS = 10000;
const NO_SESSION = "Sign in: open the newest link from ae web";
// The composer draft this tab keeps over a reload.
const DRAFT_KEY = "ae-web-draft";
const MAY_LAND = "no receipt yet: it may still land; Check again asks once more";
// A queued or busy send is asked again this often, at most this many times,
// before the page stops asking; the draft id stays, so a later send asks once
// more and never carries twice.
const SEND_AGAIN_MS = 1000;
const SEND_TRIES = 120;
const UNREACHABLE = "ae web is not reachable";
// Why nothing can be sent: the composer's words, also on every control that
// would send without a route.
const NO_ROUTE = "No orchestrator to send to";
// The key of the pinned topics. It keeps their slugs, nothing else.
const PINS_KEY = "ae-web-pins";
const PINS_MAX = 32;
// A colour choice the browser may hold. The page offers none, reads none and removes it.
const SCHEME_KEY = "ae-web-scheme";
// What was read: a base time and the newest turn seen in All and per topic. Host times, no text.
const SEEN_KEY = "ae-web-seen";
const SEEN_MAX = 200;
// The widths of the two side columns the owner has set by hand: a decimal number of px each.
const LEFT_KEY = "ae-web-left-width";
const RIGHT_KEY = "ae-web-right-width";
// Each side column: its key, its property on `main` (app.css), its limits, and the way its drag
// handle moves to widen it. The chat between them keeps CHAT_MIN px.
const LEFT = { key: LEFT_KEY, property: "--left", min: 180, max: 480, widens: 1, role: "resize-left", name: "Topic list width" };
const RIGHT = { key: RIGHT_KEY, property: "--right", min: 240, max: 560, widens: -1, role: "resize-right", name: "Right column width" };
const CHAT_MIN = 360;
// One arrow key moves a handle this far, with Shift the larger step.
const STEP_PX = 16;
const SHIFT_STEP_PX = 64;
// A turn that first shows up this much older than the newest turn already seen is
// an old one come back, not a new one.
const LATE_MICROS = 120 * 1000 * 1000;
// The most missing turns the unread book remembers: one full chat window.
const MISSING_MAX = 500;
// The most turns the chat of one topic shows, the newest; the server's topic
// document carries as many.
const TOPIC_MAX = 500;

// The keys that only modify another: pressed alone, they type nothing.
const MODIFIERS = new Set(["Shift", "Control", "Alt", "Meta"]);

// What an Enter keydown asks of a field that sends: "send", "newline" (Alt or
// Shift) or "" for no action. An Enter that confirms an input-method candidate
// (isComposing, or Safari's keyCode 229 just after it) and a held key's repeats
// never send. Ctrl or Cmd with Enter sends like a plain Enter.
function enterKey(event) {
  if (event.key !== "Enter" || event.isComposing || event.keyCode === 229 || event.repeat) {
    return "";
  }
  return event.altKey || event.shiftKey ? "newline" : "send";
}

// An on-screen keyboard takes far more of the height than the browser's own bars.
const KEYBOARD_PX = 150;
// The most height seen at each width, so also a keyboard that shrinks the whole
// page (Android) shows as height taken.
const tallest = new Map();

// Whether a touch screen shows its keyboard, on which Return breaks a line and
// the button sends. A pinch zoom takes no height. A floating or split keyboard
// takes none either, so it is not seen.
function touchKeyboard() {
  const view = window.visualViewport;
  const shown = view ? view.height * view.scale : window.innerHeight;
  const most = Math.max(tallest.get(window.innerWidth) || 0, window.innerHeight, shown);
  tallest.set(window.innerWidth, most);
  return most - shown > KEYBOARD_PX && window.matchMedia("(pointer: coarse)").matches;
}
touchKeyboard();
window.addEventListener("resize", touchKeyboard);
window.visualViewport?.addEventListener("resize", touchKeyboard);

// The keydown of a one-line field that sends: an Enter is kept from the
// browser, so a form is never submitted on its own, and only a plain Enter
// sends. A line break has no place in such a field, so Alt or Shift with Enter
// does nothing. An Enter inside an input-method composition is left to the
// input method.
function enterSends(send) {
  return (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      if (enterKey(event) === "send") {
        send();
      }
    }
  };
}

// The stored pins: only slugs, each once, at most PINS_MAX. Any other value is no
// pin. Null says the store cannot be read at all.
function readPins() {
  let text;
  try {
    text = localStorage.getItem(PINS_KEY);
  } catch (_) {
    return null;
  }
  let list = [];
  try {
    list = JSON.parse(text || "[]");
  } catch (_) {
    // A value that is no JSON holds no pin.
  }
  const pins = [];
  for (const slug of Array.isArray(list) ? list : []) {
    if (pins.length < PINS_MAX && typeof slug === "string" && slugOk(slug, 48) && !pins.includes(slug)) {
      pins.push(slug);
    }
  }
  return pins;
}

// The pinned topics, and a press that pins or unpins one. Every tab of this address
// shares the store, so a press reads it again before it writes, and a change made
// in another tab is read back at once. Once the store refuses a write, the pins
// live in this page only until it is reloaded: the page neither writes nor reads
// the store again, so its older list never replaces another tab's.
function usePins() {
  const [pins, setPins] = useState(() => readPins() || []);
  const refused = useRef(false);
  useEffect(() => {
    const changed = (event) => {
      if (!refused.current && (event.key === PINS_KEY || event.key === null)) {
        const read = readPins();
        if (read) {
          setPins(read);
        }
      }
    };
    window.addEventListener("storage", changed);
    return () => window.removeEventListener("storage", changed);
  }, []);
  const press = (slug, pin) => {
    const rest = ((!refused.current && readPins()) || pins).filter((one) => one !== slug);
    const next = pin && rest.length < PINS_MAX ? rest.concat(slug) : rest;
    if (!refused.current) {
      try {
        localStorage.setItem(PINS_KEY, JSON.stringify(next));
      } catch (_) {
        refused.current = true;
      }
    }
    setPins(next);
    return next;
  };
  return [pins, press];
}

// The colours follow the system: nothing here sets the root element's data-scheme (app.css).
// Run as the module loads.
try {
  localStorage.removeItem(SCHEME_KEY);
} catch (_) {
  // A browser that refuses its store keeps the entry, and the page does not read it.
}

// The stored reading times, or null when the store is refused, empty or wrong in any part.
const isMicros = (value) => Number.isSafeInteger(value) && value > 0;
function readSeen() {
  try {
    const { base, all, topics } = JSON.parse(localStorage.getItem(SEEN_KEY));
    const known = Object.entries(topics);
    const whole = typeof topics === "object" && !Array.isArray(topics) && known.every(([slug, at]) => slugOk(slug, 48) && isMicros(at));
    return whole && known.length <= SEEN_MAX && isMicros(base) && (all === undefined || isMicros(all))
      ? { base, all, topics: new Map(known) } : null;
  } catch (_) {
    return null;
  }
}
const seenOf = (seen, slug) => Math.max(seen.base, seen.topics.get(slug) || 0);
const newestOf = (rows, slug) => rows.reduce((at, row) => (row.tags?.includes(slug) ? Math.max(at, row.micros) : at), 0);

// Takes what another tab stored and, after a change of this tab, stores the sum with the open
// topic. Every tab keeps the same SEEN_MAX newest times, so two tabs come to rest.
function keepSeen(book, rows, active, write) {
  if (!book.started) {
    return;
  }
  const { seen } = book;
  const told = readSeen();
  seen.base = Math.max(seen.base, told?.base || 0);
  seen.all = Math.max(seen.all || 0, told?.all || 0);
  for (const [slug, at] of told?.topics || []) {
    if (at > seenOf(seen, slug)) {
      seen.topics.set(slug, at);
      // The other tab may have read a turn that this one has yet to poll.
      if (at === newestOf(rows, slug)) {
        book.opened.set(slug, book.round);
      } else {
        book.ahead.set(slug, at);
      }
    }
  }
  if (!write || document.hidden) {
    return;
  }
  if (!active && book.atEnd()) {
    seen.all = Math.max(seen.all, book.allHigh);
  } else if (active && newestOf(rows, active) > seenOf(seen, active)) {
    seen.topics.set(active, newestOf(rows, active));
  }
  const kept = [...seen.topics].sort().sort((one, other) => other[1] - one[1]).slice(0, SEEN_MAX);
  const text = JSON.stringify({ base: seen.base, all: seen.all || undefined, topics: Object.fromEntries(kept) });
  try {
    if (localStorage.getItem(SEEN_KEY) !== text) {
      localStorage.setItem(SEEN_KEY, text);
    }
  } catch (_) {
    // A browser that refuses its store keeps the marks until the page is reloaded.
  }
}

// What each topic has not shown yet. A turn is known by whether it is the owner's,
// its time, its speaker and its text. For each one the book holds an entry per copy with
// the round that first showed it and the tags it carried then. It follows the turns of
// the newest snapshot, and those that went missing but could still come back as new. For
// each topic it holds the round the topic was last open in, and how far another tab read.
function newBook() {
  return { state: null, started: false, round: 0, high: 0, turns: new Map(), shown: [], opened: new Map(), ahead: new Map(), seen: null };
}

// Takes a new snapshot into the book. The first one with a turn is the start: what
// the browser has stored says which of its turns are unread, and without a store none
// is. A copy more than there were before is new, unless it is far older than the newest
// turn seen. Then an old turn came back, as one does when a full window loses a newer turn.
function admit(book, state) {
  book.state = state;
  const rows = state.chat.rows;
  if (!book.started && !rows.length) {
    return;
  }
  book.round += book.started ? 1 : 0;
  const turns = new Map();
  let newest = book.high;
  book.shown = rows.map((row) => {
    // A seat may be named "you" too, so the owner's turns are kept apart.
    const id = [row.voice === "you", row.micros, row.who, row.body].join("\n");
    const copies = turns.get(id) || [];
    const before = book.turns.get(id) || [];
    const fresh = book.started && row.micros >= book.high - LATE_MICROS;
    const copy = before[copies.length] || { micros: row.micros, at: fresh ? book.round : 0, first: !book.started, tags: row.tags || [] };
    copies.push(copy);
    turns.set(id, copies);
    newest = Math.max(newest, row.micros);
    return copy;
  });
  // A turn stamped later than the server read it must not make later turns old.
  book.high = Math.max(book.high, Math.min(newest, state.read_at * 1000000));
  // The host gives the read second, but a reply within it can have a fraction.
  book.allHigh = Math.min(newest, state.read_at * 1000000 + 999999);
  // A missing turn is remembered while it is recent enough to pass for new when it
  // returns, as the turns of a transcript that one poll could not read do. The
  // ones that went missing last come first here; past MISSING_MAX the rest are
  // forgotten, and such a turn can count again if it returns while still recent.
  let room = MISSING_MAX;
  for (const [id, before] of book.turns) {
    const now = turns.get(id) || [];
    const gone = before.length - now.length;
    if (gone > 0 && gone <= room && before[0].micros >= book.high - LATE_MICROS) {
      turns.set(id, now.concat(before.slice(now.length)));
      room -= gone;
    }
  }
  book.turns = turns;
  // A turn stamped in the future counts as seen for its own topics only.
  const future = rows.filter((row) => row.micros > book.high).flatMap((row) => (row.tags || []).map((tag) => [tag, row.micros]));
  book.seen = book.seen || readSeen() || { base: book.high, topics: new Map(future) };
  book.started = true;
}

// How many turns of each tag arrived since its topic was last open, here, in another tab or
// before a reload. The owner's own lines never count, and neither does a tag a turn got after
// it arrived.
function unreadCounts(book, rows, active) {
  const counts = new Map();
  let first = null;
  book.shown.forEach((copy, at) => {
    const row = rows[at];
    if (row.voice === "you") {
      return;
    }
    if (!active && book.seen.all && copy.micros > book.seen.all) {
      first ??= row.key;
    }
    for (const tag of row.tags || []) {
      const before = copy.first && !book.opened.has(tag) && copy.micros > seenOf(book.seen, tag);
      if (copy.tags.includes(tag) && copy.micros > (book.ahead.get(tag) || 0) && (before || copy.at > (book.opened.get(tag) || 0))) {
        counts.set(tag, (counts.get(tag) || 0) + 1);
        if (tag === active) {
          first ??= row.key;
        }
      }
    }
  });
  return { counts, first };
}

function stored() {
  try {
    return sessionStorage.getItem(KEY) || "";
  } catch (_) {
    return "";
  }
}

function keep(secret) {
  try {
    if (secret) {
      sessionStorage.setItem(KEY, secret);
    } else {
      sessionStorage.removeItem(KEY);
    }
  } catch (_) {
    // A tab without storage keeps no session across reloads.
  }
}

// What the tab kept of the composer: a draft ae web does not hold, or an attempt
// whose answer never came, which may have carried. The draft on screen belongs
// to the topic `home`; `drafts` are the other topics', by slug.
function storedDraft() {
  const none = { text: "", body: "", tag: "", images: [], home: "", untag: false, shut: false, drafts: [] };
  try {
    const saved = JSON.parse(sessionStorage.getItem(DRAFT_KEY));
    if (saved && typeof saved.text === "string" && typeof saved.body === "string" && Array.isArray(saved.images)) {
      reached.add(draftNonce(saved.body));
      return { ...none, home: saved.tag || "", ...saved };
    }
  } catch (_) {
    // Nothing kept, or nothing this page can read.
  }
  return none;
}

// A topic with no draft.
const NO_DRAFT = { text: "", images: [], untag: false, shut: false, accepted: false };

// `more` added below the draft `base`, its images numbered on from those of `base`.
function joined(base, more) {
  if (!base.text && !base.images.length) {
    return { ...more };
  }
  const lead = base.text + "\n";
  let text = more.text;
  let top = base.images.reduce((most, image) => Math.max(most, image.n), 0);
  let shift = 0;
  const images = [...more.images].sort((a, b) => a.at - b.at).map(({ n, path, at }) => {
    const label = imageLabel(++top);
    text = text.slice(0, at + shift) + label + text.slice(at + shift + imageLabel(n).length);
    const moved = { n: top, path, at: lead.length + at + shift };
    shift += label.length - imageLabel(n).length;
    return moved;
  });
  return { ...base, text: lead + text, images: [...base.images, ...images], accepted: false };
}

function keepDraft(saved) {
  try {
    if (saved) {
      sessionStorage.setItem(DRAFT_KEY, JSON.stringify(saved));
    } else {
      sessionStorage.removeItem(DRAFT_KEY);
    }
  } catch (_) {
    // A tab without storage keeps no draft across reloads.
  }
}

// A state poll ends after 5 s, a paste after 60 s, any other request after 8 s.
function api(path, init) {
  const headers = Object.assign({}, init && init.headers);
  const secret = stored();
  if (secret) {
    headers.Authorization = "Bearer " + secret;
  }
  const deadline = path === "state" ? 5000 : path === "paste" ? 60000 : 8000;
  return fetch("/api/" + path, Object.assign({ signal: AbortSignal.timeout(deadline) }, init, {
    headers,
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
  }));
}

// A send its deadline cut is made once more before anything is said of it. The
// deadline covers the body too, so the body is read inside the retry.
const sendWhole = async (init) => {
  const answer = await api("send", init);
  return new Response(await answer.text(), answer);
};
const postSend = (init) =>
  sendWhole(init).catch((error) => (error.name === "TimeoutError" ? sendWhole(init) : Promise.reject(error)));

const posted = (body) => ({
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify(body),
});

// The one-time code from the printed link, taken once and removed from the
// address bar.
function takeCode() {
  const fragment = new URLSearchParams(location.hash.slice(1));
  const code = fragment.get("c");
  if (location.hash) {
    history.replaceState(null, "", location.pathname);
  }
  return code && /^[0-9a-f]{32}$/.test(code) ? code : "";
}

async function redeem(code) {
  const answer = await api("session", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code }),
  });
  if (!answer.ok) {
    return false;
  }
  const body = await answer.json();
  keep(typeof body.session === "string" ? body.session : "");
  return Boolean(stored());
}

function day(micros) {
  return new Date(micros / 1000).toLocaleDateString([], {
    weekday: "short",
    day: "numeric",
    month: "short",
  });
}

function clock(micros) {
  return new Date(micros / 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
}

// What a link may open: a web page, whose scheme the server matches in any case,
// or, for a link the server proved to be a file, its own file route spelled exactly.
const opensWeb = (url) => typeof url === "string" && /^https?:\/\//i.test(url);
const opensFile = (url) => typeof url === "string" && url.startsWith("/file/");
const opens = (url) => opensWeb(url) || opensFile(url);

// A link in a turn, opened in a new tab.
const anchor = (href, label) =>
  html`<a href=${href} target="_blank" rel="noopener noreferrer">${label}</a>`;

// Board paths are references. Only chat file links carry the server's proof.
const decisionLinks = (row) => (row.links || []).slice(0, 3).map((href) =>
  html`<p class="dq-text">${opensWeb(href) && !href.includes("#c=…") ? anchor(href, href) : href}</p>`);

// A turn's text with the links the server found in it: each one a link that
// opens in a new tab, the rest plain text children. A link whose range or
// href is not one the page expects stays text.
function linked(text, links) {
  const parts = [];
  let at = 0;
  for (const link of Array.isArray(links) ? links : []) {
    const { from, to, href } = link || {};
    if (!Number.isInteger(from) || !Number.isInteger(to) || from < at || to <= from ||
        to > text.length || !opens(href)) {
      continue;
    }
    parts.push(text.slice(at, from));
    parts.push(anchor(href, text.slice(from, to)));
    at = to;
  }
  parts.push(text.slice(at));
  return parts;
}

// A turn's text whose first word is a tag of one of its topics: the tag and what
// separates it from the text in a span of their own, which the page dims in All
// and hides while that topic is selected. The tag ends where the server's reader
// ends it: at white space, a closing mark or the text's end. The separator is a
// colon right after the tag with the spaces and tabs after it ("#slug: text"), or
// else one space, tab or line break, so an indented next line keeps its indent.
// Any other closing mark stays outside the span. A turn that is only the tag
// keeps it. The text itself is unchanged.
const LEAD = /^#([a-z0-9][a-z0-9-]*)(?=$|[\p{White_Space}.,;:!?)\]}"'])(?::[ \t]*|\r?\n|[ \t])?/u;
function leadTag(row, tag) {
  const found = LEAD.exec(row.body);
  if (!found || !(row.tags || []).includes(found[1])) {
    return null;
  }
  let mark = "lead-tag";
  if (!tag) {
    mark = "lead-tag dim";
  } else if (found[1] === tag && found[0].length < row.body.length) {
    mark = "lead-tag own";
  }
  return { word: found[0], mark };
}

// `parts` with the leading tag in its span, when the first part starts with the tag. A
// paragraph that is only the tag ends before the line break the tag was read with.
function tagged(parts, found) {
  const [first, ...rest] = parts;
  if (!found || typeof first !== "string" ||
      !(first.startsWith(found.word) || first === found.word.trimEnd())) {
    return parts;
  }
  const word = first.slice(0, found.word.length);
  return [html`<span class=${found.mark}>${word}</span>`, first.slice(word.length), ...rest];
}

const lead = (row, tag) => tagged(linked(row.body, row.links), leadTag(row, tag));

// A formatted turn, from the tree the server sends with it: a fixed set of elements, each
// string a text child, each address checked again before it is a link. A node of no known
// kind shows only what it holds.
const run = (nodes) => (Array.isArray(nodes) ? nodes.map(inline) : []);

function inline(node) {
  if (!Array.isArray(node)) {
    return typeof node === "string" ? node : null;
  }
  const [kind, first, second] = node;
  switch (kind) {
    case "b":
      return html`<strong>${run(first)}</strong>`;
    case "i":
      return html`<em>${run(first)}</em>`;
    case "code":
      return html`<code>${run(first)}</code>`;
    case "a":
      return opensWeb(first) ? anchor(first, run(second)) : run(second);
    case "f":
      return opensFile(first) ? anchor(first, run(second)) : run(second);
    default:
      return run(first);
  }
}

const blocks = (nodes, found) =>
  Array.isArray(nodes) ? nodes.map((node, at) => block(node, at === 0 ? found : null)) : [];

const items = (list) =>
  Array.isArray(list) ? list.map((item) => html`<li>${blocks(item)}</li>`) : [];

// `found` is the leading tag the block may start with.
function block(node, found) {
  if (!Array.isArray(node)) {
    return null;
  }
  const [kind, first, second] = node;
  switch (kind) {
    case "p":
      return html`<p>${tagged(run(first), found)}</p>`;
    case "h":
      return html`<p class="head"><strong>${run(first)}</strong></p>`;
    case "pre":
      return html`<pre>${run(first)}</pre>`;
    case "ul":
      return html`<ul>${items(first)}</ul>`;
    case "ol":
      return html`<ol start=${first}>${items(second)}</ol>`;
    default:
      return run(first);
  }
}

// The qualifier words a turn's kind already says: an answer "answers", a said
// line "said", the owner's ask "to orchestrator". The page hides those words;
// what follows them, such as a follow-up or a doubt, stays. A qualifier that is
// only those words hides whole, so it leaves no gap.
const SAID = new Map([["asked", "to orchestrator"], ["answer", "answers"], ["said", "said"]]);
function qualifier(row) {
  const words = SAID.get(row.kind) || "";
  if (words && row.what === words) {
    return html`<span class="what q">${row.what}</span>`;
  }
  if (words && row.what.startsWith(words + " · ")) {
    const cut = words.length + 3;
    return html`<span class="what"><span class="q">${row.what.slice(0, cut)}</span>${row.what.slice(cut)}</span>`;
  }
  return html`<span class="what">${row.what}</span>`;
}

function Row({ row, tag }) {
  return html`<article class=${"msg " + row.voice + " k-" + row.kind} data-tags=${(row.tags || []).join(" ")}>
    <div class="who">
      <b>${row.who}</b>
      ${row.what ? qualifier(row) : null}
      <time>${clock(row.micros)}</time>
    </div>
    ${row.body ? html`<div class=${row.md ? "bub md" : "bub"}>${row.choice || (row.md ? blocks(row.md, leadTag(row, tag)) : lead(row, tag))}</div>` : null}
  </article>`;
}

// The chat of topic `tag`: its rows, how many older turns it leaves out, and
// `live`, the state's turns of the topic. `turns` are the turns of the topic's
// card, which reach past the state's rows, or `null` until the card is read.
// Every live turn shows, whether or not the card is read again: one the card
// holds too shows once per copy, the card's order stands, and any other takes
// its place by time. The newest TOPIC_MAX show.
function topicChat(rows, tag, turns) {
  const live = rows.filter((row) => (row.tags || []).includes(tag));
  if (!turns) {
    return { rows: live, cut: 0, live };
  }
  const held = new Map();
  for (const row of turns.rows) {
    held.set(row.key, (held.get(row.key) || 0) + 1);
  }
  const extra = live.filter((row) => {
    const copies = held.get(row.key) || 0;
    held.set(row.key, copies - 1);
    return copies <= 0;
  });
  const all = [];
  let next = 0;
  for (const row of turns.rows) {
    while (next < extra.length && extra[next].micros < row.micros) {
      all.push(extra[next]);
      next += 1;
    }
    all.push(row);
  }
  all.push(...extra.slice(next));
  const over = Math.max(0, all.length - TOPIC_MAX);
  return { rows: all.slice(over), cut: turns.cut + over, live };
}

// The shared chat; with a topic selected, the topic's turns (topicChat).
// While the newest turn is in view the stream stays at it: after a new turn, a
// resize and a view switch alike. A hidden stream (a narrow screen's other
// view) reads no scroll, so hiding it never lets go of the newest turn.
// Scrolled up, the turns that arrive in this view are counted, and `report`
// hands the count and the way to the newest turn to the composer, which shows
// them as one `↓ N new` button (see Composer). Pressing it goes to the newest
// turn, and a scroll to the bottom ends the count as well. Only a turn of the
// state can be new: a topic's card brings older ones.
function Stream({ chat, tag, turns, report, absent, first, book, keepRead }) {
  // Keep the boundary of this visit even after the topic's badge clears.
  const boundary = useRef();
  const marked = useRef(null);
  const box = useRef(null);
  const end = useRef(null);
  const pinned = useRef(true);
  book.atEnd = () => pinned.current && !document.hidden && box.current?.clientHeight > 0;
  // The state's turns of this view, the rows it shows, and the keys it showed
  // when the reader was last at the newest turn.
  const liveRows = useRef([]);
  const shownRows = useRef([]);
  const seen = useRef(null);
  const [unseen, setUnseen] = useState(0);
  const mark = () => new Set(shownRows.current.map((row) => row.key));
  const caught = () => {
    if (!pinned.current) {
      pinned.current = true;
      keepRead.current(true);
    }
    seen.current = mark();
    setUnseen(0);
  };
  const toNewest = useCallback(() => {
    caught();
    if (end.current) {
      end.current.scrollIntoView({ block: "end" });
    }
  }, []);
  useEffect(() => {
    report(unseen > 0 ? { count: unseen, show: toNewest } : null);
  }, [unseen]);
  useEffect(() => () => report(null), []);
  const onScroll = useCallback((event) => {
    const box = event.currentTarget;
    if (!box.clientHeight) {
      return;
    }
    if (box.scrollHeight - box.scrollTop - box.clientHeight < 48) {
      caught();
    } else {
      pinned.current = false;
    }
  }, []);
  useEffect(() => {
    if (pinned.current) {
      if (end.current) {
        end.current.scrollIntoView({ block: "end" });
      }
      caught();
    } else {
      setUnseen(liveRows.current.filter((row) => !seen.current.has(row.key)).length);
    }
  }, [chat, turns]);
  useEffect(() => {
    const stream = box.current;
    if (!stream || typeof ResizeObserver !== "function") {
      return undefined;
    }
    const follow = new ResizeObserver(() => {
      if (pinned.current && stream.clientHeight) {
        stream.scrollTop = stream.scrollHeight;
      }
    });
    follow.observe(stream);
    if (stream.firstElementChild) {
      follow.observe(stream.firstElementChild);
    }
    return () => follow.disconnect();
  }, []);
  const { rows, cut, live = rows } = tag ? topicChat(chat.rows, tag, turns) : chat;
  liveRows.current = live;
  shownRows.current = rows;
  if (!seen.current) {
    seen.current = mark();
  }
  const back = pinned.current && first && book.returned && book.returned !== marked.current;
  if (back || (boundary.current === undefined && chat.rows.length)) {
    marked.current = book.returned;
    boundary.current = first;
  }
  if (!tag && !book.atEnd() && !boundary.current) {
    boundary.current = first;
  } else if (tag && !pinned.current && !boundary.current) {
    boundary.current = live.find((row) => row.voice !== "you" && !seen.current.has(row.key))?.key || null;
  }
  // Two copies can share a key. Only the first gets the line.
  const divideAt = boundary.current && rows.find((row) => row.key === boundary.current);
  const items = [];
  let shown = "";
  for (const row of rows) {
    const date = day(row.micros);
    if (date !== shown) {
      shown = date;
      items.push(html`<div class="day" key=${"d" + date}>${date}</div>`);
    }
    if (row === divideAt) {
      items.push(html`<div class="new-turns" role="separator" aria-label="New messages">New messages</div>`);
    }
    items.push(html`<${Row} key=${row.key} row=${row} tag=${tag} />`);
  }
  // The coverage gaps belong to All. Until a topic's card is read, its chat
  // cannot say that it has no turn.
  let empty = "No messages yet.";
  if (tag) {
    empty = turns ? "No messages with #" + tag + "." : "Reading #" + tag + ".";
  } else if (absent) {
    empty = "There is no orchestrator. To choose one, add orchestrator = <profile> under [roster] in ~/.ae/config, with a profile from [profiles]. Then run in a terminal: ae orchestrator";
  }
  return html`<div class="stream" ref=${box} onScroll=${onScroll}>
    <div class="inner">
      ${cut > 0 ? html`<p class="gap">${cut} older turns ${tag ? "with #" + tag + " " : ""}are not shown.</p>` : null}
      ${!tag ? chat.coverage.map((gap) => html`<p class="gap" key=${"c" + gap}>coverage incomplete: ${gap}</p>`) : null}
      ${!rows.length ? html`<p class="gap">${empty}</p>` : null}
      ${items}
      <div ref=${end}></div>
    </div>
  </div>`;
}

// A memo record's time as the reader's local date and time on a 24-hour clock,
// or the text as written when it is no time.
function when(text) {
  const parsed = new Date(text);
  if (!text || Number.isNaN(parsed.getTime())) {
    return text || "never";
  }
  return parsed.toLocaleString([], {
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
}

// How old a progress or a running list is, from the time of the record that
// carries it: "as of now" under a minute, then whole minutes, hours and days. An
// unreadable time shows as written, and its age is unknown. Older than this
// many ms, a value is stale.
const STALE_MS = 2 * 60 * 60 * 1000;
const asOf = (at, now) => {
  const then = Date.parse(at);
  if (Number.isNaN(then)) {
    return "as of " + at;
  }
  const minutes = Math.floor((now - then) / 60000);
  if (minutes < 1) {
    return "as of now";
  }
  if (minutes < 60) {
    return "as of " + minutes + " min";
  }
  return minutes < 1440 ? "as of " + Math.floor(minutes / 60) + " h" : "as of " + Math.floor(minutes / 1440) + " d";
};
const staleAt = (at, now) => now - Date.parse(at) > STALE_MS;

// The time of day for ages: a component draws with the clock of its own render
// and the tick only draws it again, so a changed poll never shows an old clock.
// One local timer serves every mounted age: it asks the listener for nothing, and
// it ends when the last component using it goes.
const AGE_TICK_MS = 30000;
const clockUsers = new Set();
let clockTimer = 0;
function useClock() {
  const [, tick] = useState(0);
  useEffect(() => {
    const again = () => tick((count) => count + 1);
    clockUsers.add(again);
    if (clockUsers.size === 1) {
      clockTimer = setInterval(() => clockUsers.forEach((draw) => draw()), AGE_TICK_MS);
    }
    return () => {
      clockUsers.delete(again);
      if (clockUsers.size === 0) {
        clearInterval(clockTimer);
      }
    };
  }, []);
  return Date.now();
}

// How long a question waits, rounded down: nothing under a minute, for a time in the future or
// without one. Only this line is drawn again by the clock, and it keeps its height while it is
// empty, so a button under it never moves.
function Waits({ since }) {
  const minutes = Math.floor((useClock() / 1000 - since) / 60);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);
  return html`<span class="waits" data-role="waits">${minutes < 1 ? ""
    : "waits " + (hours < 1 ? minutes + " min" : days < 1 ? hours + " h" : days + (days === 1 ? " day" : " days"))}</span>`;
}
const waitsSince = (since) => (Number.isInteger(since) ? html`<${Waits} since=${since} />` : null);

// A topic's progress: a thin bar, its percent, and the age of the record that
// said it. Past STALE_MS the whole block is muted and says "stale".
function Meter({ progress }) {
  const now = useClock();
  const stale = staleAt(progress.at, now);
  return html`<div class=${"meter" + (stale ? " stale" : "")} data-role="topic-progress">
    <progress value=${progress.value} max="100" aria-label="Progress"></progress>
    <div class="mm">
      <span class="pct">${progress.value}%</span>
      <span data-role="progress-age" title=${progress.at}>${asOf(progress.at, now)}</span>
      ${stale ? html`<span class="stale-mark">stale</span>` : null}
    </div>
  </div>`;
}

// What runs for a topic now: each item as text, how many more there are, and
// the age of the record that said it, muted and marked "stale" like the bar.
function Running({ running, fresh }) {
  const now = useClock();
  const stale = staleAt(running.at, now);
  const age = (at) => {
    const minutes = Math.floor((now - at * 1000) / 60000);
    if (!at || minutes < 0) return "—";
    return minutes < 60 ? minutes + "m" : minutes < 1440 ? Math.floor(minutes / 60) + "h" : Math.floor(minutes / 1440) + "d";
  };
  return html`<div><div class=${"running" + (stale ? " stale" : "")} data-role="topic-running">
    <ul>
      ${running.items.map((item, at) => html`<li key=${at}>${item}</li>`)}
      ${running.more > 0 ? html`<li class="more">+${running.more} more</li>` : null}
    </ul>
    <p class="mm">
      <span data-role="running-age" title=${running.at}>${asOf(running.at, now)}</span>
      ${stale ? html`<span class="stale-mark">stale</span>` : null}
    </p>
    </div>
    ${running.sessions?.length ? html`<div data-role="topic-sessions">
      <h3>Sessions</h3>
      ${running.sessions.map(({ name, state, at }) => html`
        <div key=${name} data-role="topic-session" data-session=${name}>
          <span title=${name}>${name}</span>
          ${fresh && state ? html`<span data-role="session-state" data-state=${state}>${state}</span>
            <span data-role="session-age">${age(at)}</span>` : null}
        </div>`)}
      ${running.sessions_more ? html`<span data-role="sessions-more">+${running.sessions_more} more</span>` : null}
    </div>` : null}
  </div>`;
}

const GROUPS = {
  needs_you: "Needs you",
  moving: "Moving",
  quiet: "Quiet",
  parked: "Parked",
  closed: "Closed",
  unreadable: "Unreadable",
};

function TopicRow({ row, group, owed, choose }) {
  const mine = decides(row, owed);
  const waits = replies(row);
  // A press keeps the focus where it was, so a draft being typed stays focused.
  return html`<button
    class="row"
    onMouseDown=${(event) => event.preventDefault()}
    onClick=${() => choose(row.slug)}
  >
    <span class=${"dot " + group}></span>
    <span class="nm">${row.title || row.slug}</span>
    <span class="meta" title=${row.reviewed}>${when(row.reviewed)}</span>
    <span class="ln">#${row.slug}${mine ? " · waits on you (" + mine + ")" : waits ? " · waiting for a reply (" + waits + ")" : ""}</span>
  </button>`;
}

// The DECIDE items that still need the person, by id, each with its time; the time of the oldest
// that names a topic, none when one has no time; how many name it; and the words for them.
const owedItems = (desk) => new Map((desk ? desk.decide : []).filter((row) => row.needs_you).map((row) => [row.item, row.since]));
const oldest = (row, owed) => Math.min(...row.waits.filter((wait) => wait.kind === "decide" && owed.has(wait.item)).map((wait) => owed.get(wait.item)));
const decides = (row, owed) => row.waits.filter((wait) => wait.kind === "decide" && owed?.has(wait.item)).length;
const replies = (row) => row.waits.filter((wait) => wait.kind === "ask").length;
const answered = (wait, decide) => decide?.some((row) => row.item === wait.item && row.text === wait.text && !row.needs_you);
const decisionWords = (count) => count + (count === 1 ? " decision" : " decisions");

// The side panel's groups, top to bottom. A topic sits in the first group whose
// `has` it meets, so it is listed once. A closed topic that is neither pinned nor
// waited on sits in the hidden group: the panel leaves it out, All topics lists
// it. The last group is folded: a topic there shows while the fold is open or
// while it is the selected one.
const SIDE_GROUPS = [
  // Needs you: the state `needs` or a DECIDE item that still needs the person. A topic that
  // waits only for a reply waits in the next group, because there is nothing to do.
  { id: "needs", label: "Needs you", has: (row, pins, owed) => row.state === "needs" || decides(row, owed) > 0 },
  { id: "reply", label: "Waiting for a reply", has: (row) => replies(row) > 0 },
  { id: "moving", label: "Moving", has: (row) => row.state === "moving" },
  { id: "pinned", label: "Pinned", has: (row, pins) => pins.includes(row.slug) },
  { id: "other", label: "Unreadable", has: (row) => row.state === null && filed(row) },
  { id: "closed", label: "Closed", hidden: true, has: (row) => row.state === "closed" },
  { id: "rest", label: "Quiet, parked", fold: true, has: () => true },
];
const groupOf = (row, pins, owed) => SIDE_GROUPS.find((group) => group.has(row, pins, owed));

// Whether a topic has a row of its own, neither folded nor hidden; `keepsUnpinned`
// asks the same as if the topic were not pinned. An open decision of `owed` keeps a closed one.
const keeps = (row, pins, owed) => {
  const group = groupOf(row, pins, owed);
  return !group.fold && !group.hidden;
};
const keepsUnpinned = (row, owed) => keeps(row, [], owed);

function deskRow(desk, slug) {
  for (const group of desk ? desk.groups : []) {
    const row = group.rows.find((one) => one.slug === slug);
    if (row) {
      return row;
    }
  }
  return null;
}

// Whether a topic may stay selected. One that is not closed may, wherever its
// row is. A closed one needs a row of its own, unless it is `shut`: the one that
// was closed with no row of its own when the owner opened or unpinned it.
const selectable = (row, pins, shut, owed) =>
  row.state !== "closed" || keeps(row, pins, owed) || row.slug === shut;

// The desk's topics in the side panel's groups, each newest activity first: the
// later of the last review and the newest chat turn that names the topic. The
// sort is stable, so a tie keeps the desk's order. An empty group is left out.
function sideGroups(desk, pins, turns) {
  const spoken = new Map();
  for (const turn of turns) {
    for (const tag of turn.tags || []) {
      spoken.set(tag, Math.max(spoken.get(tag) || 0, turn.micros));
    }
  }
  const lists = SIDE_GROUPS.map((group) => ({ group, topics: [] }));
  const owed = owedItems(desk);
  for (const { group: server, rows } of desk.groups) {
    for (const row of rows) {
      // In microseconds, as a turn's time is; an unreadable review counts as 0.
      const at = Math.max(Date.parse(row.reviewed) * 1000 || 0, spoken.get(row.slug) || 0);
      const list = lists[SIDE_GROUPS.indexOf(groupOf(row, pins, owed))];
      list.topics.push({ row, server, pinned: pins.includes(row.slug), at });
    }
  }
  for (const list of lists) {
    list.topics.sort((one, other) => other.at - one.at);
  }
  return lists.filter((list) => list.topics.length);
}

// One row of the side panel. A press keeps the focus where it was, so a draft
// being typed stays focused.
function SideRow({ slug, label, title, group, pinned, unread, decisions, since, active, select }) {
  return html`<button
    type="button"
    class="tab"
    data-role=${slug ? "side-row" : "side-all"}
    data-slug=${slug || null}
    data-pinned=${pinned ? "" : null}
    aria-current=${active ? "true" : null}
    title=${title || null}
    onMouseDown=${(press) => press.preventDefault()}
    onClick=${() => select(slug)}
  >
    ${group ? html`<span class=${"dot " + group}></span>` : null}
    ${slug ? null : html`<svg class="ico" viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M2.5 3h11v7.5H8L5 13v-2.5H2.5z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>`}
    <span class="tl">${label}</span>
    ${unread ? html`<span class="n" data-role="unread">${unread}</span>` : null}
    ${decisions ? html`<span class="dc" data-role="decisions">${decisionWords(decisions)}</span>` : null}
    ${waitsSince(since)}
  </button>`;
}

// The dead seats the fleet read names, and how many there are; none without it.
function deadSeats(fleet) {
  const rows = Array.isArray(fleet?.dead) ? fleet.dead : [];
  return { rows, total: Math.max(rows.length, Number.isInteger(fleet?.dead_total) ? fleet.dead_total : 0) };
}

// Each dead seat with its way back, a command to copy: the page runs none.
function DeadSeats({ dead }) {
  const more = dead.total - dead.rows.length;
  return html`${dead.rows.map(({ session, seat }) => html`<li
      class="dead" data-role="dead-seat" data-session=${session} data-seat=${seat} key=${session + " " + seat}
    >
      <span class="dot needs_you"></span>
      <span class="nm">${seat + " · " + session}</span>
      <code data-role="dead-way">${"ae @" + session + " relaunch " + seat}</code>
    </li>`)}
    ${more > 0 ? html`<li class="dead-more" data-role="dead-more">and ${more} more</li>` : null}`;
}

// The side panel's shown groups. Needs you also shows for what is not a topic.
function shownGroups(lists, also) {
  const shown = lists.filter(({ group }) => !group.hidden);
  return !also || shown.some(({ group }) => group.id === "needs") ? shown
    : [{ group: SIDE_GROUPS[0], topics: [] }, ...shown];
}

// The tooltip of the side panel's first row, the chat without a topic.
const WHOLE_CHAT = "The whole ae chat. A message from here has no topic.";
const SIDE_ROWS = "button:is([data-role=side-all],[data-role=side-row])";
const CURRENT_SIDE_ROW = SIDE_ROWS + "[aria-current=true]";

function moveSideFocus(event) {
  const { key, target, currentTarget } = event;
  if ((key !== "ArrowUp" && key !== "ArrowDown") || !target.matches(SIDE_ROWS) ||
      event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) {
    return;
  }
  const rows = [...currentTarget.querySelectorAll(SIDE_ROWS)];
  const step = key === "ArrowUp" ? -1 : 1;
  event.preventDefault();
  rows[rows.indexOf(target) + step]?.focus();
}

// How far the panel has to scroll to show `element` whole: below zero up, above
// zero down, zero when it is in view. One taller than the panel gets its top
// shown.
function offBy(panel, element) {
  if (!element) {
    return 0;
  }
  const box = panel.getBoundingClientRect();
  const own = element.getBoundingClientRect();
  const top = own.top - box.top;
  const bottom = own.bottom - box.bottom;
  return top < 0 ? top : Math.max(0, Math.min(bottom, top));
}

// How far the panel has to scroll to show its selected row whole: the row's own
// item, so a progress bar under a Moving row shows with it.
const cutOff = (panel) => offBy(panel, panel.querySelector(CURRENT_SIDE_ROW)?.closest("li"));

// The ae row first, then the "Topics" heading and the groups; `active` is "" for
// that row, the whole orchestrator chat without a topic. The row and the heading
// are inside the panel, so the panel's top stays level with the right panel's,
// and they share a first child. The panel scrolls to show the selected row when
// the selection changes, and when a change would push a row it showed whole out
// of view. A row the owner scrolled away from stays away. While a narrow screen
// hides the panel, it neither scrolls nor reads a scroll. Whether the last group
// is open lives in this page only. Opening it scrolls the group into view when it
// is cut off: whole when it fits, else its heading at the top.
function SidePanel({ lists, unread, active, select, dead, owed, untagged, since, overview }) {
  const panel = useRef(null);
  const follow = useRef(true);
  const last = useRef(active);
  const opened = useRef(false);
  const [unfolded, setUnfolded] = useState(false);
  const focused = document.activeElement;
  const hadFocus = panel.current?.contains(focused);
  const show = useCallback(() => {
    if (follow.current && panel.current && panel.current.clientHeight) {
      panel.current.scrollTop += cutOff(panel.current);
    }
  }, []);
  useLayoutEffect(() => {
    if (last.current !== active) {
      last.current = active;
      follow.current = true;
    }
    show();
    const nav = panel.current;
    if (opened.current && nav?.clientHeight) {
      const group = nav.querySelector("[data-action=toggle-group]")?.closest(".sgroup");
      nav.scrollTop += offBy(nav, group);
      follow.current = Math.abs(cutOff(nav)) <= 1;
    }
    opened.current = false;
    // A row can move to a new list and be remounted. Recover focus only if
    // the render left it on the document and the panel is still visible.
    if (hadFocus && nav?.clientHeight && document.activeElement === document.body) {
      const same = focused.dataset.action === "toggle-group"
        ? nav.querySelector("[data-action=toggle-group]")
        : [...nav.querySelectorAll(SIDE_ROWS)].find((row) => row.dataset.slug === focused.dataset.slug);
      (same || nav.querySelector(CURRENT_SIDE_ROW))?.focus({ preventScroll: true });
    }
  });
  useEffect(() => {
    window.addEventListener("resize", show);
    return () => window.removeEventListener("resize", show);
  }, []);
  const scrolled = (event) => {
    if (event.currentTarget.clientHeight) {
      follow.current = Math.abs(cutOff(event.currentTarget)) <= 1;
    }
  };
  // A press on the selected row shows it whole again, also after a scroll away.
  const pick = (slug) => {
    if (slug === active) {
      follow.current = true;
      show();
    }
    select(slug);
  };
  // A topic in the Moving group shows its progress under its row.
  const topic = ({ row, server, pinned }, side) => {
    const title = row.title || row.slug;
    const count = unread.get(row.slug) || 0;
    const open = decides(row, owed);
    const words = [
      title,
      "#" + row.slug,
      GROUPS[server] || server,
      pinned && "pinned",
      open && decisionWords(open),
      count && count + " unread",
    ];
    return html`<li key=${row.slug}><${SideRow}
      slug=${row.slug}
      label=${title}
      title=${words.filter(Boolean).join(" · ")}
      group=${server}
      pinned=${pinned}
      unread=${count}
      decisions=${open}
      since=${oldest(row, owed)}
      active=${active === row.slug}
      select=${pick}
    />${side === "moving" && row.progress ? html`<${Meter} progress=${row.progress} />` : null}</li>`;
  };
  return html`<nav
    class="side"
    aria-label="Topics"
    ref=${panel}
    onScroll=${scrolled}
    onKeyDown=${moveSideFocus}
  >
    <div class="side-top">
      <ul><li><${SideRow} slug="" label="ae orchestrator" title=${WHOLE_CHAT} active=${!active} select=${pick} /></li></ul>
      <h2 class="side-head">Topics</h2>
    </div>
    ${shownGroups(lists, dead.total || untagged).map(({ group, topics }) => {
      const rows = group.fold && !unfolded ? topics.filter(({ row }) => row.slug === active) : topics;
      const heading = "side-" + group.id + "-head";
      const list = "side-" + group.id + "-list";
      const extra = group.id === "needs" && dead.total ? dead : null;
      const loose = group.id === "needs" ? untagged : 0;
      const label = html`${group.label} <span>${topics.length + (extra ? extra.total : 0) + loose}</span>`;
      return html`<div class="sgroup" data-group=${group.id} key=${group.id}>
        <h2 class=${group.fold ? "sg fold-heading" : "sg"} id=${heading}>
          ${group.fold ? html`<button
              type="button"
              class="sg-fold"
              data-action="toggle-group"
              aria-expanded=${unfolded ? "true" : "false"}
              aria-controls=${list}
              onMouseDown=${(down) => down.preventDefault()}
              onClick=${() => {
                opened.current = !unfolded;
                setUnfolded(!unfolded);
              }}
            >${label}</button>` : label}
        </h2>
        <ul id=${list} aria-labelledby=${heading}>${rows.map((entry) => topic(entry, group.id))}${loose
          ? html`<li key="untagged"><button
              type="button" class="tab" data-role="untagged-needs"
              onMouseDown=${(press) => press.preventDefault()} onClick=${overview}
            ><span class="dot needs_you"></span><span class="tl">${decisionWords(loose) + " without a topic"}</span>${waitsSince(since)}</button></li>`
          : null}${extra ? html`<${DeadSeats} dead=${extra} />` : null}</ul>
      </div>`;
    })}
  </nav>`;
}

// A decision text as the page shows it: without a `#reserved` that is its last
// word. That marker of the retired reserved category is inert text now, so
// nothing shows or acts on it; `#reserved` anywhere else is an ordinary tag. A
// text that is only the marker shows as empty. White space is Rust's, as the
// board and the app split words: U+FEFF is none, U+0085 is one.
function withoutLegacyMarker(text) {
  const chars = Array.from(text);
  const space = (at) => isRustSpace(chars[at].codePointAt(0));
  let end = chars.length;
  while (end > 0 && space(end - 1)) {
    end -= 1;
  }
  let start = end;
  while (start > 0 && !space(start - 1)) {
    start -= 1;
  }
  if (chars.slice(start, end).join("") !== "#reserved") {
    return text;
  }
  let head = start;
  while (head > 0 && space(head - 1)) {
    head -= 1;
  }
  return chars.slice(0, head).join("");
}

// A tagged decision's text as All shows it: without its trailing words that are
// one of its tags, because its links say them. A text that is only such words
// stays whole.
function decisionLine(row) {
  const shown = withoutLegacyMarker(row.text);
  // Words at even places, the white space between them at odd ones.
  const words = shown.trimEnd().split(/(\s+)/);
  const said = (word) => word.startsWith("#") && row.tags.includes(word.slice(1));
  let end = words.length;
  while (end > 0 && said(words[end - 1])) {
    end -= 2;
  }
  const kept = end > 0 ? words.slice(0, end).join("") : "";
  return kept.trim() ? kept : shown;
}

// The All row's panel. The new-topic line comes first, so it never moves. Then
// what waits for the owner: every decision, one that tags no topic answered here,
// a tagged one by its question with a link to its topic's card. A decision that
// arrives moves the Revisit line under it down. All topics lists every topic in
// the side panel's order (`lists`): its groups, the hidden and the folded one too,
// each newest activity first.
function AllPanel({ desk, lists, open, revisit, lines, route }) {
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const owed = owedItems(desk);
  const all = [];
  for (const { topics } of lists) {
    for (const { row, server } of topics) {
      const words = (row.slug + " " + (row.title || "")).toLowerCase();
      if (!needle || words.includes(needle)) {
        all.push(html`<${TopicRow} key=${"a" + row.slug} row=${row} group=${server} owed=${owed} choose=${open} />`);
      }
    }
  }
  const untagged = desk.decide.filter((row) => row.tags.length === 0);
  const tagged = desk.decide.filter((row) => row.tags.length > 0);
  // The archives left unread show only while one is damaged: one being written
  // or not proven from the seat is routine and says nothing to act on.
  const skipped = desk.skipped;
  const left = skipped.claimed + skipped.unproven + skipped.invalid;
  return html`<aside class="panel allp" data-panel="all" aria-label="All topics">
    <${NewTopic} lines=${lines} route=${route} desk=${desk} />
    ${desk.decide.length
      ? html`<section class="decisions" data-section="decisions">
          <div class=${owed.size ? "grp need" : "grp"}><span>Decisions</span>${owed.size ? html`<span>${owed.size}</span>` : null}</div>
          ${untagged.length
            ? html`<div data-section="untagged">
                ${untagged.map(
                  (row) => html`<${DecisionAnswer}
                    key=${row.item}
                    lines=${lines}
                    route=${route}
                    item=${row.item}
                    text=${row.text}
                    decision=${row}
                    compose=${desk.compose || COMPOSE}
                    tag=""
                  />`,
                )}
              </div>`
            : null}
          ${tagged.map(
            (row) => html`<div class="dline" key=${row.item} data-item=${row.item}>
              <p class="dq-text"><span class="mute sm">${row.item}</span> ${row.choices ? row.choices.question : decisionLine(row)}</p>
              ${decisionLinks(row)}
              ${waitsSince(row.since)}
              ${row.answered && !row.needs_you ? html`<p class="dq-text">Answered: ${row.answered.n}) ${row.answered.label}</p>` : null}
              <p class="dlinks">
                ${row.tags.map(
                  (tag) => html`<button
                    type="button"
                    class="link"
                    key=${tag}
                    data-action="open-tab"
                    data-slug=${tag}
                    onClick=${() => open(tag)}
                  >#${tag}</button>`,
                )}
              </p>
            </div>`,
          )}
        </section>`
      : null}
    ${revisit.entry
      ? html`<${Revisit} entry=${revisit.entry} count=${revisit.count} next=${revisit.next} open=${open} walk=${revisit.walk} />`
      : null}
    <div class="grp"><span>All topics</span><span>${all.length}</span></div>
    <input
      type="search"
      name="topic-search"
      placeholder="Search topics"
      aria-label="Search topics"
      value=${query}
      onInput=${(event) => setQuery(event.currentTarget.value)}
    />
    ${all}
    ${desk.gaps.map((gap, at) => html`<p class="note" key=${"g" + at}>${gap}</p>`)}
    ${skipped.invalid > 0
      ? html`<p class="note">
          ${left} archives not read: ${skipped.claimed} being written, ${skipped.unproven} not proven from
          the orchestrator seat, ${skipped.invalid} damaged.
        </p>`
      : null}
  </aside>`;
}

// Every shown field of a card, each with the record it came from. The title is
// the card's heading, so it is no field.
const FIELDS = [
  ["state", "State"],
  ["what", "What"],
  ["last", "Last"],
  ["next", "Next"],
  ["src", "Sources"],
  ["close", "Closed because"],
];

// The two kinds of wait: a DECIDE item on the board waits for the owner; an
// open ask from the owner's console is owed to the owner.
const WAITS = [
  ["decide", "Waits for you"],
  ["ask", "Owed to you"],
];

// Whether a recorded state says what the card's group already says: `needs`
// under Needs you, or the group's own word. Such a state is not shown again.
const sameState = (state, group) => (state === "needs" ? group === "needs_you" : state === group);

// A record's source: its time; the tooltip holds its session, its
// incarnation's uuid and the time as written.
function Source({ origin }) {
  return html`<span class="src" title=${origin.session + " · " + origin.uuid + " · " + origin.at}>${when(origin.at)}</span>`;
}

// Whether two records come from the same session, incarnation and time.
const sameOrigin = (one, other) =>
  Boolean(one && other) && one.session === other.session && one.uuid === other.uuid && one.at === other.at;

// The selected topic's panel: its card and the decisions that wait on it. The
// header shows the time of the newest record once, its source in the tooltip; a
// field or an earlier record shows its own only when it differs from that one.
// The title is the heading and a state the group already says is not repeated.
function Card({ card, running, fresh, closeLine, outcome, lines, route, decide, compose, pinned, full, pin }) {
  const fields = card.fields;
  const origin = card.origin || null;
  const own = (record) => (sameOrigin(record, origin) ? null : html`<${Source} origin=${record} />`);
  const shown = ([key]) => fields[key] && !(key === "state" && sameState(fields.state.value, card.group));
  // Only Quiet, Moving and Parked cards can be closed from here; a card with a
  // wait shows the button disabled and says why, a closed or unreadable one
  // shows none.
  const closable = Boolean(card.verdict);
  const needs = card.group === "needs_you";
  const blocked = needs || (card.waits.length > 0 && !["closed", "unreadable"].includes(card.group));
  // A decision the person answered waits on them no more: its answer is on its way or done.
  const done = (wait) => answered(wait, decide);
  const stranded = closable && !route;
  return html`<aside class="panel card" data-panel="topic" data-slug=${card.slug} aria-label="Topic">
    <div class="hd">
      <h2>${fields.title ? fields.title.value : card.slug}</h2>
      <button
        type="button"
        class="pin"
        data-action="pin"
        aria-pressed=${pinned ? "true" : "false"}
        disabled=${full}
        onMouseDown=${(down) => down.preventDefault()}
        onClick=${() => pin(card.slug, !pinned)}
      ><span aria-hidden="true">${pinned ? "★" : "☆"}</span> ${pinned ? "Pinned" : "Pin"}</button>
    </div>
    ${full ? html`<p class="note">${PINS_MAX} topics are pinned; unpin one first.</p>` : null}
    <p class="sub">
      #${card.slug} · ${GROUPS[card.group] || card.group}${card.reviewed
        ? html` · <span data-role="card-origin" title=${origin ? origin.session + " · " + origin.uuid : null}>${when(card.reviewed)}</span>`
        : null}
    </p>
    ${WAITS.map(([kind, name]) => {
      const waits = card.waits.filter((wait) => wait.kind === kind);
      const over = waits.every(done);
      return waits.length
        ? html`<div class=${over ? "fld" : "fld need"} key=${kind}>
            <h3>${over ? "Answered" : name}</h3>
            <ul class=${kind === "decide" ? "dqs" : ""}>${waits.map((wait, at) =>
              html`<li key=${kind + at}>${kind === "decide" && wait.item
                ? html`<${DecisionAnswer}
                    lines=${lines}
                    route=${route}
                    item=${wait.item}
                    text=${wait.text}
                    decision=${decide.find((row) => row.item === wait.item && row.text === wait.text) || null}
                    compose=${compose}
                    mark=${wait.id}
                    tag=${card.slug}
                  />`
                : html`${wait.text}${wait.id ? html` <span class="mute sm">${wait.id}</span>` : null}`}</li>`,
            )}</ul>
          </div>`
        : null;
    })}
    ${card.unreadable !== null
      ? html`<div class="fld need"><h3>Unreadable checkpoint</h3><p class="raw">${card.unreadable}</p></div>`
      : null}
    ${fields.progress ? html`<div class="fld"><h3><span>Progress</span></h3><${Meter} progress=${fields.progress} /></div>` : null}
    ${running ? html`<div class="fld"><h3><span>Running</span></h3><${Running} running=${running} fresh=${fresh} /></div>` : null}
    ${FIELDS.filter(shown).map(
      ([key, name]) => html`<div class="fld" key=${key}>
        <h3><span>${name}</span>${own(fields[key])}</h3>
        <p class="raw">${fields[key].value}</p>
      </div>`,
    )}
    ${card.history.length
      ? html`<details class="fld hist-box">
          <summary><h3>Earlier records</h3> <span class="cnt">${card.history.length}</span></summary>
          <ul class="hist">${card.history.map(
            (entry, at) => html`<li key=${"h" + at}>
              ${own(entry)}
              ${entry.fields.map(
                ([name, value], n) => html`<div class="raw" key=${n}>${name ? html`<span class="mute">${name + ": "}</span>` : null}${value}</div>`,
              )}
            </li>`,
          )}</ul>
        </details>`
      : null}
    ${closable || blocked
      ? html`<div class="cact">
          <button class="dq-btn cl-line" disabled=${!closable || !route} title=${stranded ? NO_ROUTE : null} onClick=${closeLine}>
            Close with one line
          </button>
        </div>`
      : null}
    ${stranded ? html`<p class="note" data-role="no-route">${NO_ROUTE}</p>` : null}
    ${outcome ? html`<p class="note cl-note" role="status">${outcome}</p>` : null}
    ${blocked
      ? html`<p class="note">${!needs && card.waits.every(done)
          ? "This topic cannot be closed until the orchestrator removes the answered decision."
          : (needs ? "This topic is under Needs you" : "This topic waits for a reply") + ", so it cannot be closed from here."}</p>`
      : null}
  </aside>`;
}

// Why a send cannot work, as one plain sentence, and the detail its tooltip
// adds: what ae knows of the session and its own reason. A tooltip that names
// the session never calls it the orchestrator, so a session named
// `orchestrator` reads plainly too. Null while the page has a route, because
// then a send can work and there is nothing to say.
function cannotSend(state) {
  if (state.route) {
    return null;
  }
  const seat = state.orchestrator || {};
  const name = typeof seat.name === "string" ? seat.name : "";
  const why = typeof seat.why === "string" ? seat.why : "";
  if (seat.state === "absent") {
    return { words: "Cannot send: there is no orchestrator.", tip: "No ae session is the orchestrator." };
  }
  if (seat.state === "stopped") {
    const who = name ? "Session " + name : "The orchestrator";
    return { words: "Cannot send: the orchestrator is stopped.", tip: who + " does not run" + (why ? ": " + why : "") + "." };
  }
  if (seat.state === "proven") {
    return { words: "Cannot send: the orchestrator is not ready.", tip: "ae cannot send to " + (name || "it") + " now." };
  }
  // A gap, or a word this page does not know.
  return { words: "Cannot send: ae cannot check the orchestrator.", tip: name && why ? name + ": " + why : why || name };
}

// A width the browser keeps for `column`, or null when it keeps none that reads
// as whole px in decimal digits. One outside the limits counts as the nearer
// limit and stays as it is stored.
function readWidth(column) {
  let text = null;
  try {
    text = localStorage.getItem(column.key);
  } catch (_) {
    // A store that cannot be read holds no width.
  }
  const digits = (text || "").trim();
  return /^-?\d+$/.test(digits) ? Math.min(column.max, Math.max(column.min, Number(digits))) : null;
}

// What `column` shows now, and the widths a handle may give it: its limits, and
// no more than leaves the chat CHAT_MIN px. The right column yields to the left
// one (app.css), so the left one may take all but the right one's least.
function columnRange(main, column) {
  const left = main.querySelector(":scope > .left").getBoundingClientRect().width;
  const own = column === LEFT ? left : main.querySelector(":scope > .panel").getBoundingClientRect().width;
  const room = Math.floor(main.clientWidth - CHAT_MIN - (column === LEFT ? RIGHT.min : left));
  return { now: Math.round(own), min: column.min, max: Math.max(column.min, Math.min(column.max, room)) };
}

// The drag handle on the inner edge of a side column; its parent is `main`. The
// column keeps the style sheet's default until the owner drags the handle or
// presses an arrow key on it, and the browser keeps that width. A double click
// or Home goes back to the default. The style sheet bounds what shows, so a
// narrow window changes no kept width.
function Handle({ column }) {
  const handle = useRef(null);
  // The drag under way: its pointer, where and at what width it began, and the
  // width it last gave, null until the pointer moves.
  const drag = useRef(null);
  const [width, setWidth] = useState(() => readWidth(column));
  const [dragging, setDragging] = useState(false);
  const range = () => columnRange(handle.current.parentElement, column);
  const measure = () => {
    const { now, min, max } = range();
    handle.current.setAttribute("aria-valuenow", now);
    handle.current.setAttribute("aria-valuemin", min);
    handle.current.setAttribute("aria-valuemax", max);
  };
  useLayoutEffect(() => {
    const main = handle.current.parentElement;
    if (width === null) {
      main.style.removeProperty(column.property);
    } else {
      main.style.setProperty(column.property, width + "px");
    }
    measure();
  });
  // A new window size or left column width changes what the handle may give.
  useEffect(() => {
    if (typeof ResizeObserver !== "function") {
      return undefined;
    }
    const main = handle.current.parentElement;
    const watch = new ResizeObserver(measure);
    watch.observe(main);
    watch.observe(main.querySelector(":scope > .left"));
    return () => watch.disconnect();
  }, []);
  const keep = (next) => {
    try {
      if (next === null) {
        localStorage.removeItem(column.key);
      } else {
        localStorage.setItem(column.key, String(next));
      }
    } catch (_) {
      // The width holds in this page only.
    }
  };
  const set = (next) => {
    setWidth(next);
    keep(next);
  };
  const within = (wanted) => {
    const { min, max } = range();
    return Math.round(Math.min(max, Math.max(min, wanted)));
  };
  // A press takes the pointer and leaves the focus where it was. One drag runs
  // at a time: until its own pointer ends it, other presses, the keys and a
  // double click change nothing.
  const down = (event) => {
    if (drag.current || !event.isPrimary || event.button !== 0) {
      return;
    }
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { pointer: event.pointerId, from: event.clientX, width: range().now, before: width, last: null };
    setDragging(true);
  };
  const move = (event) => {
    const held = drag.current;
    if (!held || event.pointerId !== held.pointer || (held.last === null && event.clientX === held.from)) {
      return;
    }
    held.last = within(held.width + column.widens * (event.clientX - held.from));
    setWidth(held.last);
  };
  // A drag that ends at another width keeps it. A press that never moved, or a
  // drag back to where it began, leaves the kept width as it was.
  const release = (event) => {
    const held = drag.current;
    if (!held || event.pointerId !== held.pointer) {
      return;
    }
    drag.current = null;
    setDragging(false);
    if (held.last === held.width) {
      setWidth(held.before);
    } else if (held.last !== null) {
      keep(held.last);
    }
  };
  const reset = () => {
    if (!drag.current) {
      set(null);
    }
  };
  // The arrow keys move the handle itself, so each widens the column it moves
  // away from.
  const onKeyDown = (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) {
      return;
    }
    const way = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (event.key === "Home") {
      event.preventDefault();
      reset();
    } else if (way) {
      event.preventDefault();
      const { now } = range();
      const next = within(now + way * column.widens * (event.shiftKey ? SHIFT_STEP_PX : STEP_PX));
      if (!drag.current && next !== now) {
        set(next);
      }
    }
  };
  return html`<div
    ref=${handle}
    class="resize"
    role="separator"
    tabindex="0"
    aria-orientation="vertical"
    aria-label=${column.name}
    data-role=${column.role}
    data-drag=${dragging ? "" : undefined}
    onPointerDown=${down}
    onPointerMove=${move}
    onPointerUp=${release}
    onPointerCancel=${release}
    onLostPointerCapture=${release}
    onDblClick=${reset}
    onKeyDown=${onKeyDown}
  ></div>`;
}

// The standing line under the topic list: nothing about the orchestrator while
// a send can work, else why it cannot; then the version and the fleet line.
function Standing({ state, signedOut }) {
  const blocked = state ? cannotSend(state) : null;
  const version = state ? "ae " + state.version : "";
  const fleet = fleetLine(state ? state.fleet : null);
  return html`<footer class="standing" data-role="standing">
    ${state ? null : html`<span data-role="seat">${signedOut ? NO_SESSION : "connecting"}</span>`}
    ${blocked ? html`<span class="st-need" data-role="seat" title=${blocked.tip || null}>${blocked.words}</span>` : null}
    ${version ? html` <span class="mute" data-role="version">${version}</span>` : null}
    ${state ? html`<span class="fleet" data-role="fleet" title=${fleet.title}>${fleet.text}</span>` : null}
  </footer>`;
}

// The fleet line: the running sessions, the orchestrator not counted, then the
// agent counts of the app's sidebar summary (docs/app.md, Layout) as
// `Sessions S · Agents N · Working W`, with ` · Background B` when B is nonzero.
// Each count carries `+?` while session liveness or a running roster is unknown.
// The title adds the remaining agents and the sessions that need you. A
// missing, failed or malformed count reads `Sessions ?`, never an old number.
function fleetLine(fleet) {
  const whole = (value) => Number.isInteger(value) && value >= 0;
  const unknown = typeof fleet?.unread_relays_unknown === "string" && fleet.unread_relays_unknown ?
    "Relay replies unread: unknown (" + fleet.unread_relays_unknown + ")" : "";
  const relays = unknown || (whole(fleet?.unread_relays) && fleet.unread_relays > 0 ?
    "Relay replies unread: " + fleet.unread_relays + (fleet.unread_relays_partial === true ? "+?" : "") : "");
  const background = fleet?.background === undefined ? 0 : fleet.background;
  if (!fleet || !whole(fleet.sessions) || !whole(fleet.agents) || !whole(fleet.working) ||
      !whole(background) || !whole(fleet.needy) || fleet.working > fleet.agents - background) {
    return { text: "Sessions ?" + (relays ? " · " + relays : ""),
      title: "The fleet could not be read." + (relays ? " " + relays + "." : "") };
  }
  const partial = fleet.partial === true;
  const more = partial ? "+?" : "";
  const least = partial ? "at least " : "";
  const count = (value, one, many) => least + value + " " + (value === 1 ? one : many);
  const sentence = (words) => words.charAt(0).toUpperCase() + words.slice(1) + ".";
  const backgroundWords = background > 0 ? least + background + " background, " : "";
  const lines = [
    sentence(count(fleet.agents, "live agent", "live agents") + " in " +
      count(fleet.sessions, "running session", "running sessions") +
      ", the orchestrator not counted: " +
      least + fleet.working + " working, " + backgroundWords +
      least + (fleet.agents - fleet.working - background) + " not working"),
    sentence(count(fleet.needy, "session needs you", "sessions need you")),
  ];
  if (partial) {
    lines.push("Some running sessions could not be read.");
  }
  if (relays) lines.push(relays + ".");
  return {
    // Each name keeps its number on one line: a narrow column breaks only at a dot.
    text: "Sessions\u00a0" + fleet.sessions + more + " · Agents\u00a0" + fleet.agents + more +
      " · Working\u00a0" + fleet.working + more +
      (background > 0 ? " · Background\u00a0" + background + more : "") +
      (relays ? " · " + relays : ""),
    title: lines.join(" "),
  };
}

function pause(ms) {
  return new Promise((done) => setTimeout(done, ms));
}

// The words of a refusal the server sent, or its status.
async function refusal(answer) {
  try {
    const body = await answer.json();
    if (body && typeof body.error === "string") {
      return body.error;
    }
  } catch (_) {
    // No JSON: the status says it.
  }
  return "ae web answered " + answer.status;
}

// A receipt as the page shows it: a label for the outcome and the server's
// words verbatim. The words of an unknown outcome already say so.
function receiptNote(receipt) {
  const words = typeof receipt.words === "string" ? receipt.words : "";
  const id = typeof receipt.id === "string" ? receipt.id : "";
  if (receipt.outcome === "sent") {
    return { kind: "sent", label: "Delivered", words, id };
  }
  if (receipt.outcome === "refused") {
    return { kind: "refused", label: "refused", words, id };
  }
  return { kind: "unknown", label: "", words: words || "unknown", id };
}

function line(kind, words) {
  return { kind, label: "", words, id: "" };
}

// A delivered note is final, so its request id is only in its tooltip; a
// refused or unknown one shows the id, which a check may need.
const idTip = (note) => (note.kind === "sent" && note.id ? "Request id " + note.id : null);
const idShown = (note) => (note.id && note.kind !== "sent" ? note.id : "");

// A new draft: the draft id (nonce) is minted and the exact body, text, route
// and id, is fixed. Resolves to { body } or, when no draft could be made, to
// { note } saying why; nothing was sent then.
async function draft(route, text, decide) {
  const answer = await api("nonce");
  if (answer.status !== 200) {
    return { note: line("error", answer.status === 401 ? NO_SESSION : await refusal(answer)) };
  }
  const minted = await answer.json();
  const nonce = minted && typeof minted.nonce === "string" ? minted.nonce : "";
  if (!nonce) {
    return { note: line("error", "ae web gave no draft id") };
  }
  const body = { text, route: route.id, nonce };
  if (decide) {
    body.decide = decide;
  }
  return { body: JSON.stringify(body) };
}

// The draft id a body carries, for the controls of a draft that waits.
function draftNonce(body) {
  try {
    const parsed = JSON.parse(body);
    return parsed && typeof parsed.nonce === "string" ? parsed.nonce : "";
  } catch (_) {
    return "";
  }
}

// The server's words, and what a full cap means.
const plainly = (words) => (words.includes("waiting: cap-full") ? words + ": ten lines have no answer" : words);

// A draft that waits, as the server words it (202), with what its controls
// need, or null for a 202 that names no draft id and no words: that one is
// only "queued", as before, and gets no controls.
async function waitNote(answer, nonce) {
  let row = null;
  try {
    row = await answer.json();
  } catch (_) {
    row = null;
  }
  const named = row && typeof row.id === "string" && row.id && typeof row.words === "string" && row.words;
  if (!named) {
    return null;
  }
  const state = typeof row.state === "string" ? row.state : "queued";
  // Retry only where the server offers it: a steered pause may have landed in
  // the running turn and offers Withdraw alone.
  const retry = row.retry === true;
  row.words = plainly(row.words);
  return { kind: "wait", label: "", words: row.words, id: "", state, retry, nonce };
}

// The draft ids for which some request drew an answer that is not a plain 503,
// that is a receipt, a 202, any other status, or none at all (the network, the
// clock). Such a draft may have been accepted, so only a draft whose every request was
// refused with a 503 can be said not to have been sent. It outlives every
// carry of the draft and ends with the receipt or the refusal that settles it.
const reached = new Set();

// The words a 503 names its cause with, or "" when it names none.
async function whyBusy(answer) {
  try {
    const body = await answer.json();
    if (body && typeof body.why === "string") {
      return body.why.slice(0, 200);
    }
  } catch (_) {
    // No JSON: the listener named nothing.
  }
  return "";
}

// Whether a 200 carries a receipt the page can settle a draft with: one of the
// outcomes the server writes (a moved route answers 409, not 200) and its words.
const OUTCOMES = ["sent", "refused", "unknown"];
const shapedReceipt = (receipt) =>
  receipt !== null && typeof receipt === "object" && OUTCOMES.includes(receipt.outcome) && typeof receipt.words === "string";

// The label of the button of an open draft: pressed, it asks again with the
// same body and id. Only a draft no request of which was ever accepted or
// lost is sent by that press.
const againLabel = (note) => (note && note.unsent ? "Send again" : "Check again");

// One carry: posts the exact body again and again until the server answers
// with a receipt, SEND_AGAIN_MS apart, and shows each wait through `show`. A
// draft the server keeps waiting for its seat (a 202 with its id and words) is
// asked about for as long as it waits; any other 202 and a busy listener (503)
// count against SEND_TRIES, and no 202 resets the count. It resolves to
// { receipt }, the server's receipt (200) whatever its outcome; to { spent,
// note }, a refusal of this very body (400, 409, 410, 413 and the other 4xx but
// 401 and 408), when nothing was sent and the next send is a new draft id; or to
// { open, note }, no receipt: a lost session (401), a request cut by its
// deadline (408), any other answer, the end of the tries or an unreachable
// listener. The body may have carried, so the caller keeps it and asks again
// with the same body and id. The end of the tries says the draft was not sent
// ({ open, note } with `unsent`) only when every request for its id so far was
// a 503, which refuses a draft before it is accepted; otherwise it says the
// draft may still land.
async function carry(body, show) {
  const nonce = draftNonce(body);
  const settled = (done) => {
    reached.delete(nonce);
    return done;
  };
  try {
    let tries = 0;
    let why = "";
    while (tries < SEND_TRIES) {
      const answer = await postSend({
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body,
      });
      if (answer.status !== 503) {
        reached.add(nonce);
      }
      if (answer.status === 200) {
        const receipt = await answer.json();
        if (shapedReceipt(receipt)) {
          return settled({ receipt });
        }
        // A 200 that carries no receipt, or one the page cannot read, is an
        // answer nobody can settle the draft with: it was reached, so it stays
        // open with its id and may still have landed.
        return { open: true, note: line("error", MAY_LAND) };
      }
      if (answer.status === 202) {
        const waiting = await waitNote(answer, nonce);
        if (!waiting) {
          tries += 1;
        }
        show({ ...(waiting || line("wait", "queued")), kept: true });
        await pause(SEND_AGAIN_MS);
        continue;
      }
      if (answer.status === 503) {
        tries += 1;
        why = await whyBusy(answer);
        show(line("wait", why ? "busy, retrying: " + why : "busy, retrying"));
        await pause(SEND_AGAIN_MS);
        continue;
      }
      const note = line("error", answer.status === 401 ? NO_SESSION : await refusal(answer));
      const open = answer.status === 401 || answer.status === 408;
      if (answer.status >= 400 && answer.status < 500 && !open) {
        return settled({ spent: true, note });
      }
      return { open: true, note };
    }
    if (reached.has(nonce)) {
      return { open: true, note: line("error", MAY_LAND) };
    }
    const words = "not sent: " + (why || "ae web stayed busy") + "; nothing was typed; Send again sends it now";
    return { open: true, note: { ...line("error", words), unsent: true } };
  } catch (error) {
    reached.add(nonce);
    const why = error.name === "TimeoutError" ? MAY_LAND : UNREACHABLE + "; Check again asks once more";
    return { open: true, note: line("error", why) };
  }
}

// ---------------------------------------------------------------------------
// Two owner lines sent from the desk: the answer to a decision (`D67 <answer>`)
// and a new topic (`#<slug> new <title>`). One press sends: it is checked
// against the board, then drafted and carried at once. A press captures the
// route and, for a decision, the bind of the text shown, and they are never
// retargeted.

// How long a topic asked for is shown as asked: a filed topic that shows up ends it sooner.
const ASKED_MS = 10 * 60 * 1000;
// A row is a filed topic when the orchestrator recorded it: a title, a state or a review. The
// server also shows a bare row for each tag of an open ask, with none of the three, and the
// request for a new topic is such an ask, so that row is no proof the topic exists.
const filed = (row) => row.title !== null || row.state !== null || row.reviewed !== "";
const SLUG_FOLD = { "ä": "ae", "ö": "oe", "ü": "ue", "ß": "ss" };
const ONE_LINE = "One line only: no line break or control character.";
const COMPOSE = { slug_max: 48, title_max: 80, answer_max: 120 };

// The characters Rust's str::trim strips: the Unicode White_Space set. U+FEFF
// is not in it, so String.trim, which strips it, is never used for a line.
function isRustSpace(code) {
  return (
    (code >= 0x09 && code <= 0x0d) ||
    code === 0x20 ||
    code === 0x85 ||
    code === 0xa0 ||
    code === 0x1680 ||
    (code >= 0x2000 && code <= 0x200a) ||
    code === 0x2028 ||
    code === 0x2029 ||
    code === 0x202f ||
    code === 0x205f ||
    code === 0x3000
  );
}

function rustTrim(text) {
  const chars = Array.from(text);
  let from = 0;
  let to = chars.length;
  while (from < to && isRustSpace(chars[from].codePointAt(0))) {
    from += 1;
  }
  while (to > from && isRustSpace(chars[to - 1].codePointAt(0))) {
    to -= 1;
  }
  return chars.slice(from, to).join("");
}

// A typed line part as the page sends it: 1 to `max` Unicode scalar values with
// no control character, line break or paragraph break once trimmed. The raw text
// is checked first, so a break or control character at either end is refused as
// it is anywhere else and never trimmed away; a refused text is returned empty.
// The problem is empty for an empty text, which only disables the button.
function lineText(raw, max) {
  if (REASON_BAD.test(raw)) {
    return { text: "", problem: ONE_LINE };
  }
  const text = rustTrim(raw);
  const length = Array.from(text).length;
  if (length > max) {
    return { text, problem: "At most " + max + " characters; this has " + length + "." };
  }
  return { text, problem: "" };
}

// A slug as ae::topic::is_slug takes it: a lowercase letter or digit first,
// then lowercase letters, digits and hyphens, at most `max` bytes.
function slugOk(slug, max) {
  return slug.length <= max && /^[a-z0-9][a-z0-9-]*$/.test(slug);
}

// The slug a title suggests: umlauts folded, lowercase, every other run of
// characters one hyphen, no hyphen at either end, cut at `max`.
function deriveSlug(title, max) {
  let folded = "";
  for (const ch of rustTrim(title).toLowerCase()) {
    folded += SLUG_FOLD[ch] || ch;
  }
  const slug = folded.replace(/[^a-z0-9]+/g, "-").replace(/^-+/, "");
  return slug.slice(0, max).replace(/-+$/, "");
}

const BLANK = Object.freeze({
  phase: "idle",
  fields: Object.freeze({}),
  note: null,
  line: "",
  item: "",
  bind: "",
});

// What the owner says about one decision before anything is sent.
const QUIET_TALK = Object.freeze({ shown: false, text: "", phase: "idle", note: null, body: "" });
// The longest question or objection, in Unicode scalar values.
const TALK_MAX = 500;

// The lines in flight, one record per key: "<item> <bind>" for a decision and
// "topic" for a new topic. A record is idle (editable), send (drafting or
// carrying), open (no receipt: the same body is asked again) or sent (a
// decision already answered). The decision's text is part of its
// key, so a board that changed the text starts a new record: an answer, a
// receipt or a Check again never lands on text it was not made for. Every view
// that shows one decision shares one record, and its talk, so an open attempt
// outlives a change of the selected topic.
function makeLines(live, redraw) {
  const rec = (key, item, bind) => {
    if (!live.recs.has(key)) {
      live.recs.set(key, { ...BLANK, fields: {}, item: item || "", bind: bind || "" });
    }
    return live.recs.get(key);
  };
  const current = (item) => live.decide.find((row) => row.item === item) || null;
  // A record whose text left the board: it ends with what it could say. One
  // that was being sent, or may have been, is kept in `detached` as its own
  // attempt; while any attempt for an item is kept there, the item warns that
  // an earlier answer may have reached the orchestrator.
  const supersede = (key, r) => {
    live.recs.delete(key);
    if (r.phase === "open" || r.phase === "send") {
      live.detached.add(r);
    } else if (r.phase === "idle" && r.fields.answer) {
      live.said.set(r.item, line("error", "The decision changed: your answer was cleared."));
    }
    redraw();
  };
  // An attempt that certainly sent nothing (no POST was made, or the server
  // refused that body) stops warning; it takes no other attempt's warning along.
  const sentNothing = (r) => {
    live.detached.delete(r);
  };
  const unsure = (item) => [...live.detached].some((one) => one.item === item);
  const talking = (item) => {
    if (!live.talks.has(item)) {
      live.talks.set(item, { ...QUIET_TALK });
    }
    return live.talks.get(item);
  };
  const api = {
    talk: (item) => live.talks.get(item) || QUIET_TALK,
    showTalk(item) {
      talking(item).shown = true;
      redraw();
    },
    typeTalk(item, text) {
      const t = talking(item);
      if (t.phase !== "idle") {
        return;
      }
      t.text = text;
      t.note = null;
      redraw();
    },
    // A question or objection is an ordinary chat line, `#<tag> D67: <words>`,
    // sent as the composer sends: no countdown and no decision proof. An open
    // attempt posts its exact body again.
    async discuss(item, tag, words) {
      const t = talking(item);
      if (t.phase === "send") {
        return;
      }
      if (!t.body && !live.route) {
        t.note = line("error", NO_ROUTE);
        redraw();
        return;
      }
      t.phase = "send";
      t.note = line("wait", t.body ? "asking again" : "sending");
      redraw();
      try {
        if (!t.body) {
          const made = await draft(live.route, (tag ? "#" + tag + " " : "") + item + ": " + words);
          if (!made.body) {
            t.phase = "idle";
            t.note = made.note;
            redraw();
            return;
          }
          t.body = made.body;
        }
        const done = await carry(t.body, (note) => {
          t.note = note;
          redraw();
        });
        if (done.receipt) {
          t.note = receiptNote(done.receipt);
          t.body = "";
          t.phase = "idle";
          if (t.note.kind !== "refused") {
            t.text = "";
          }
        } else if (done.spent) {
          t.note = done.note;
          t.body = "";
          t.phase = "idle";
        } else {
          t.note = done.note;
          t.phase = "open";
        }
      } catch (_) {
        t.phase = t.body ? "open" : "idle";
        t.note = line("error", UNREACHABLE + (t.body ? "; Check again asks once more" : ""));
      }
      redraw();
    },
    key: (item, bind) => item + " " + bind,
    get: (key) => live.recs.get(key) || BLANK,
    said: (item) =>
      unsure(item)
        ? line("error", "An earlier answer to " + item + " may have reached the orchestrator: the decision changed, reload.")
        : live.said.get(item) || null,
    asked: () => live.asked.filter((one) => Date.now() - one.at < ASKED_MS && !live.known.has(one.slug)).map((one) => one.slug),
    set(key, name, value, owner) {
      api.setMany(key, { [name]: value }, owner);
    },
    setMany(key, fields, owner) {
      const r = rec(key, owner ? owner.item : "", owner ? owner.bind : "");
      if (r.phase !== "idle") {
        return;
      }
      r.fields = { ...r.fields, ...fields };
      r.note = null;
      live.said.delete(r.item);
      redraw();
    },
    // One press sends the line. A decision is sent only while the board's own
    // row still holds its bind and offers `choice`, "" for a typed answer; a
    // new topic only while its slug has no row. The record
    // leaves idle before the first await, so a second press finds it busy.
    async press(key, text, decide, slug, choice) {
      const r = rec(key, decide ? decide.item : "", decide ? decide.bind : "");
      if (r.phase !== "idle") {
        return;
      }
      const row = decide ? current(decide.item) : null;
      const option = choice && row?.choices?.options.find((one) => String(one.n) === choice);
      const offered =
        !decide ||
        (Boolean(row) &&
          row.bind === decide.bind &&
          (choice ? Boolean(option) : !row.choices));
      if (!offered) {
        r.note = line("error", "Not sent: the decision changed, reload.");
        redraw();
        return;
      }
      if (!live.route) {
        r.note = line("error", NO_ROUTE);
        redraw();
        return;
      }
      if (slug && live.occupied.has(slug)) {
        r.note = line("error", "Not sent: #" + slug + " is a topic already.");
        redraw();
        return;
      }
      r.phase = "send";
      r.line = text;
      r.display = option ? decide.item + ": " + option.label : text;
      r.decide = decide;
      r.slug = slug || "";
      r.route = live.route;
      r.note = line("wait", "sending");
      r.body = "";
      live.said.delete(r.item);
      redraw();
      try {
        const made = await draft(r.route, r.line, r.decide);
        if (!made.body) {
          r.phase = "idle";
          r.note = made.note;
          sentNothing(r);
          redraw();
          return;
        }
        const now = r.decide ? current(r.decide.item) : null;
        if (r.decide && (live.recs.get(key) !== r || !now || now.bind !== r.decide.bind)) {
          // The decision changed while the draft id was asked for: its proof is
          // stale, so nothing is posted. The board is read here, not only the
          // record, because a snapshot reaches `live.decide` before the effect
          // that retires the record runs; its fields go too, so that retiring
          // it says nothing more than the detached path does.
          r.phase = "idle";
          r.fields = {};
          sentNothing(r);
          redraw();
          return;
        }
        r.body = made.body;
        await api.carry(r);
      } catch (_) {
        r.phase = r.body ? "open" : "idle";
        r.note = line("error", UNREACHABLE + (r.body ? "; Check again asks once more" : ""));
        if (!r.body) {
          sentNothing(r);
        }
        redraw();
      }
    },
    // The frozen body, posted again until the server answers it. `r` is the
    // record the attempt belongs to, so a record that has left the board is
    // only ever updated, never shown again.
    async carry(r) {
      const done = await carry(r.body, (note) => {
        r.note = note;
        redraw();
      });
      if (done.receipt) {
        const shown = receiptNote(done.receipt);
        if (shown.kind === "refused") {
          // Nothing was sent: the draft stays to be edited and sent as a new one.
          r.phase = "idle";
          r.note = shown;
          sentNothing(r);
        } else if (r.decide) {
          r.phase = "sent";
          r.note =
            shown.kind === "sent"
              ? { kind: "sent", label: "", words: 'Answered "' + r.display + '": waiting for the orchestrator.', id: shown.id }
              : shown;
        } else {
          // A new topic is done with: the form is free for the next one.
          r.phase = "idle";
          r.note = shown;
          r.fields = {};
          if (shown.kind === "sent" && r.slug && !live.known.has(r.slug)) {
            live.asked = live.asked.filter((one) => one.slug !== r.slug);
            live.asked.push({ slug: r.slug, at: Date.now() });
            api.sweepAsked();
          }
        }
      } else if (done.spent) {
        r.phase = "idle";
        r.note = done.note;
        sentNothing(r);
      } else {
        r.phase = "open";
        r.note = done.note;
      }
      redraw();
    },
    async check(key) {
      const r = live.recs.get(key);
      if (!r || r.phase !== "open") {
        return;
      }
      r.phase = "send";
      r.note = line("wait", "asking again");
      redraw();
      try {
        await api.carry(r);
      } catch (_) {
        r.phase = "open";
        r.note = line("error", UNREACHABLE + "; Check again asks once more");
        redraw();
      }
    },
    // The asked topics that now have a row or have waited too long stop being
    // kept, and a timer redraws the page at the oldest one's expiry, because a
    // quiet page gets no new snapshot to do it.
    sweepAsked() {
      clearTimeout(live.askedTimer);
      const now = Date.now();
      live.asked = live.asked.filter((one) => now - one.at < ASKED_MS && !live.known.has(one.slug));
      if (live.asked.length) {
        const due = Math.min(...live.asked.map((one) => one.at + ASKED_MS)) - now;
        live.askedTimer = setTimeout(() => {
          api.sweepAsked();
          redraw();
        }, Math.max(due, 0) + 10);
      }
    },
    // A new snapshot: a record whose decision text left the board ends, an
    // asked topic that now has a row (or has waited too long) stops being shown.
    reconcile() {
      for (const [key, r] of [...live.recs]) {
        const row = r.item ? current(r.item) : null;
        if (r.item && (!row || row.bind !== r.bind)) {
          supersede(key, r);
        }
      }
      for (const item of [...live.said.keys()]) {
        if (!current(item)) {
          live.said.delete(item);
        }
      }
      for (const r of [...live.detached]) {
        if (!current(r.item)) {
          live.detached.delete(r);
        }
      }
      api.sweepAsked();
    },
  };
  return api;
}

// The lines in flight for the whole page, and what moves them: every snapshot
// reconciles them.
function useLines(state) {
  const [, setVersion] = useState(0);
  const box = useRef(null);
  if (box.current === null) {
    const live = { recs: new Map(), talks: new Map(), said: new Map(), detached: new Set(), asked: [], askedTimer: 0, known: new Set(), occupied: new Set(), route: null, decide: [] };
    live.api = makeLines(live, () => setVersion((n) => n + 1));
    box.current = live;
  }
  const live = box.current;
  const desk = state && state.desk ? state.desk : null;
  live.route = state ? state.route : null;
  live.decide = desk && desk.decide ? desk.decide : [];
  const rows = desk ? desk.groups.flatMap((group) => group.rows) : [];
  // occupied: any row, bare or filed, which the form and the countdown fences refuse a new topic for;
  // known: the filed ones, which are the only proof for the asked chip.
  live.occupied = new Set(rows.map((row) => row.slug));
  live.known = new Set(rows.filter(filed).map((row) => row.slug));
  useEffect(() => {
    live.api.reconcile();
  }, [state]);
  return live.api;
}

// What one line control says: a paste it refused, or the note the last
// attempt left (or, for a record that has none yet, what its predecessor on
// this item said).
function lineNote(r, pasted, said) {
  if (pasted) {
    return line("error", pasted);
  }
  return r.note || (r.phase === "idle" ? said : null);
}

function Note({ note }) {
  return note
    ? html`<p class=${"receipt k-" + note.kind} data-role="status" role="status" title=${idTip(note)}>
          ${note.label ? html`<b>${note.label}</b>${note.words ? " " : ""}` : null}${note.words}
          ${idShown(note) ? html` <span class="mute sm">${note.id}</span>` : null}
        </p>
        ${note.nonce ? html`<${WaitControls} note=${note} />` : null}`
    : null;
}

// The controls of a draft that waits: Withdraw takes a queued or paused one
// back, and Retry asks before a paused one is pasted again, then Confirm or
// Keep. The next ask about the draft shows what became of it.
function WaitControls({ note }) {
  const [asked, setAsked] = useState("");
  const [said, setSaid] = useState("");
  if (note.state !== "queued" && note.state !== "paused") {
    return null;
  }
  // The answer of one control: its JSON, or null with the refusal shown.
  const settle = async (sent) => {
    try {
      const answer = await sent;
      if (answer.status >= 400) {
        setSaid(answer.status === 401 ? NO_SESSION : await refusal(answer));
        return null;
      }
      setSaid("");
      return await answer.json();
    } catch (_) {
      setSaid(UNREACHABLE);
      return null;
    }
  };
  const withdraw = () => {
    setAsked("");
    settle(api("withdraw", posted({ nonce: note.nonce })));
  };
  const retry = async () => {
    const reply = await settle(api("retry", posted({ nonce: note.nonce, step: "ask" })));
    if (reply && reply.state === "confirm") {
      setAsked(typeof reply.words === "string" ? reply.words : "retry may paste a second copy");
    }
  };
  const decide = (step) => {
    setAsked("");
    settle(api("retry", posted({ nonce: note.nonce, step })));
  };
  return html`<p class="wait-controls">
    ${asked
      ? html`<span>${asked}</span>
          <button type="button" class="dq-btn" data-action="confirm" onClick=${() => decide("confirm")}>Confirm</button>
          <button type="button" class="dq-btn" data-action="keep" onClick=${() => decide("keep")}>Keep</button>`
      : html`<button type="button" class="dq-btn" data-action="withdraw" onClick=${withdraw}>Withdraw</button>
          ${note.state === "paused" && note.retry
            ? html`<button type="button" class="dq-btn" data-action="retry" onClick=${retry}>Retry</button>`
            : null}`}
    ${said ? html` <span class="mute sm">${said}</span>` : null}
  </p>`;
}

// A paste that holds a line break or a control character is refused whole,
// before the input ever sees it. True when it was refused.
const PASTE_REFUSED = "Paste cancelled: the text holds a line break or control character.";

function refusesPaste(event) {
  const clip = event.clipboardData ? event.clipboardData.getData("text") : "";
  if (REASON_BAD.test(clip)) {
    event.preventDefault();
    return true;
  }
  return false;
}

// The controls of one line: the status and the Check again of an open one.
function LineActions({ lines, id, r, pasted, said }) {
  return html`<${Note} note=${lineNote(r, pasted, said)} />
    ${r.phase === "open"
      ? html`<button type="button" class="dq-btn" data-action="check" onClick=${() => lines.check(id)}>
          ${againLabel(r.note)}
        </button>`
      : null}`;
}

// One decision of the board with its answer. `decision` is the board's own row
// for it, and the controls are live only when its text is the text shown here: a
// card that is behind the board shows its text with every control off. A text
// that reads as numbered options is answered by one of them, as `D67 2`: one click on an
// option sends it, and the recommended one is filled. Any other text takes one
// typed line, sent by Enter or Answer. `tag` is the topic whose card shows it, for
// talk about it.
function DecisionAnswer({ lines, route, item, text, decision, compose, mark, tag }) {
  const aligned = Boolean(decision) && decision.text === text;
  const choices = aligned ? decision.choices : null;
  const key = aligned ? lines.key(item, decision.bind) : "";
  const r = aligned ? lines.get(key) : BLANK;
  const [pasted, setPasted] = useState("");
  const raw = r.fields.answer || "";
  const checked = lineText(raw, compose.answer_max);
  const typed = checked.problem ? "" : checked.text;
  const idle = r.phase === "idle";
  const live = aligned && idle && Boolean(route);
  // The one press that sends `<item> <reply>`; `choice` is the option's number, "" for a typed line.
  const answered = aligned ? decision.answered : null;
  const answer = (choice) => {
    const reply = choice ? String(choice) : typed;
    if (live && reply !== "") {
      lines.press(key, item + " " + reply, { item, bind: decision.bind }, "", choice ? String(choice) : "");
    }
  };
  const submit = (event) => {
    event.preventDefault();
    if (!choices) {
      answer("");
    }
  };
  const heading = (words) =>
    html`<p class="dq-text"><span class="mute sm">${item}</span> ${words}${mark ? html` <span class="mute sm">${mark}</span>` : null}</p>`;
  return html`<form class="decision-answer dq" data-item=${item} tabIndex="-1" onSubmit=${submit}>
    ${heading(choices ? choices.question : withoutLegacyMarker(text))}
    ${aligned ? decisionLinks(decision) : null}
    ${aligned ? waitsSince(decision.since) : null}
    ${answered
      ? html`<p class="dq-text">Answered: ${answered.n}) ${answered.label}</p>${decision.needs_you
          ? html`<p class="note" data-role="not-delivered">The orchestrator did not get it. Send ${item + " " + answered.n} again from the chat.</p>`
          : null}`
      : choices
      ? html`<fieldset class="dq-choices" data-role="choices" disabled=${!live} aria-label=${"Options for " + item}>
            ${choices.options.map(
              (option) => html`<button
                type="button"
                key=${option.n}
                class="dq-choice"
                data-action="choose"
                data-choice=${option.n}
                data-recommended=${option.n === choices.recommend ? "" : null}
                title=${route ? null : NO_ROUTE}
                onClick=${() => answer(option.n)}
              >
                <span>${option.n}) ${option.label}</span>
                ${option.n === choices.recommend ? html`<span class="dq-rec">recommended</span>` : null}
              </button>`,
            )}
          </fieldset>`
      : html`<div class="dq-row">
          <input
            class="dq-input"
            type="text"
            name=${"answer-" + item}
            data-field="answer"
            aria-label=${"Answer to " + item}
            placeholder="Answer"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            enterkeyhint="send"
            value=${raw}
            readOnly=${!idle}
            disabled=${!aligned}
            onInput=${(event) => {
              setPasted("");
              lines.set(key, "answer", event.currentTarget.value, { item, bind: decision.bind });
            }}
            onPaste=${(event) => {
              if (refusesPaste(event)) {
                setPasted(PASTE_REFUSED);
              }
            }}
            onKeyDown=${enterSends(() => answer(""))}
          />
          <button type="submit" class="dq-go" data-action="answer" disabled=${!live || typed === ""}>Answer</button>
        </div>`}
    ${aligned && idle && !choices && checked.problem ? html`<p class="dq-hint" data-role="problem">${checked.problem}</p>` : null}
    ${aligned
      ? html`<${LineActions} lines=${lines} id=${key} r=${r} pasted=${pasted} said=${lines.said(item)} />`
      : html`<p class="dq-hint" data-role="problem">This text is not the board's now: waiting for the next refresh.</p>`}
    ${aligned ? html`<${Talk} lines=${lines} route=${route} item=${item} tag=${tag} />` : null}
    ${aligned && !route ? html`<p class="dq-hint" data-role="no-route">${NO_ROUTE}</p>` : null}
  </form>`;
}

// Talk about one decision instead of answering it: its own line, its own
// status and Check again. It sits after the answer's status in the form, and
// Enter in it never presses Answer. Without a route nothing new is sent; an open
// attempt still checks its own receipt.
function Talk({ lines, route, item, tag }) {
  const t = lines.talk(item);
  const [pasted, setPasted] = useState("");
  const checked = lineText(t.text, TALK_MAX);
  const idle = t.phase === "idle";
  const open = t.phase === "open";
  const ready = open || (idle && Boolean(route) && checked.text !== "" && checked.problem === "");
  const send = () => {
    if (ready) {
      lines.discuss(item, tag, checked.text);
    }
  };
  return html`<div class="dq-talk">
    ${t.shown
      ? html`<div class="dq-row">
          <input
            class="dq-input"
            type="text"
            name=${"talk-" + item}
            data-field="talk"
            aria-label=${"Question or objection about " + item}
            placeholder="Question or objection"
            autocomplete="off"
            enterkeyhint="send"
            value=${t.text}
            readOnly=${!idle}
            onInput=${(event) => {
              setPasted("");
              lines.typeTalk(item, event.currentTarget.value);
            }}
            onPaste=${(event) => {
              if (refusesPaste(event)) {
                setPasted(PASTE_REFUSED);
              }
            }}
            onKeyDown=${enterSends(send)}
          />
          <button type="button" class="dq-btn" data-action="talk-send" disabled=${!ready} onClick=${send}>
            ${open ? againLabel(t.note) : "Send"}
          </button>
        </div>`
      : html`<button
          type="button"
          class="dq-btn"
          data-action="talk"
          disabled=${!route}
          title=${route ? null : NO_ROUTE}
          onClick=${() => lines.showTalk(item)}
        >
          Talk it over
        </button>`}
    ${idle && t.shown && checked.problem ? html`<p class="dq-hint" data-role="problem">${checked.problem}</p>` : null}
    <${Note} note=${pasted ? line("error", pasted) : t.note} />
  </div>`;
}

// A request for a new topic: a title, the slug it suggests (or one typed) and
// the exact line the orchestrator will read.
function NewTopic({ lines, route, desk }) {
  const compose = desk.compose || COMPOSE;
  const r = lines.get("topic");
  const [pasted, setPasted] = useState("");
  const idle = r.phase === "idle";
  const manual = Boolean(r.fields.manual);
  const checked = lineText(r.fields.title || "", compose.title_max);
  const derived = deriveSlug(checked.text, compose.slug_max);
  const slug = manual ? r.fields.slug || "" : derived;
  const taken = desk.groups.some((group) => group.rows.some((row) => row.slug === slug));
  let problem = checked.problem;
  if (!problem && checked.text) {
    if (!slugOk(slug, compose.slug_max)) {
      problem = "The slug is lowercase letters, digits and hyphens, starting with a letter or digit, at most " + compose.slug_max + ".";
    } else if (taken) {
      problem = "#" + slug + " is a topic already.";
    }
  }
  const ready = idle && Boolean(route) && checked.text !== "" && !problem;
  const preview = checked.text && slugOk(slug, compose.slug_max) ? "#" + slug + " new " + checked.text : "";
  const ask = () => {
    if (ready) {
      lines.press("topic", preview, null, slug, "");
    }
  };
  const submit = (event) => {
    event.preventDefault();
    ask();
  };
  const onPaste = (event) => {
    if (refusesPaste(event)) {
      setPasted(PASTE_REFUSED);
    }
  };
  const onKeyDown = enterSends(ask);
  const asked = lines.asked();
  return html`<form class="new-topic dq" onSubmit=${submit}>
    <div class="dq-row">
      <input
        class="dq-input"
        type="text"
        name="topic-title"
        data-field="title"
        aria-label="Title of a new topic"
        placeholder="New topic: title"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        enterkeyhint="send"
        value=${r.fields.title || ""}
        readOnly=${!idle}
        onInput=${(event) => {
          setPasted("");
          lines.set("topic", "title", event.currentTarget.value);
        }}
        onPaste=${onPaste}
        onKeyDown=${onKeyDown}
      />
      <button type="submit" class="dq-go" data-action="new-topic" disabled=${!ready}>Ask</button>
    </div>
    ${manual
      ? html`<input
          class="dq-input dq-slug"
          type="text"
          name="topic-slug"
          data-field="slug"
          aria-label="Slug of a new topic"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          value=${slug}
          readOnly=${!idle}
          onInput=${(event) => {
            setPasted("");
            lines.set("topic", "slug", event.currentTarget.value);
          }}
          onPaste=${onPaste}
          onKeyDown=${onKeyDown}
        />`
      : null}
    <p class="dq-preview" data-role="preview">${preview}</p>
    ${checked.text && !manual
      ? html`<button
          type="button"
          class="dq-btn"
          data-action="edit-slug"
          disabled=${!idle}
          onClick=${() => lines.setMany("topic", { manual: true, slug: derived })}
        >
          Edit slug
        </button>`
      : null}
    ${idle && problem ? html`<p class="dq-hint" data-role="problem">${problem}</p>` : null}
    <${LineActions} lines=${lines} id="topic" r=${r} pasted=${pasted} said=${null} />
    ${asked.map((name) => html`<p class="dq-asked" data-role="asked" key=${name}>asked for #${name}</p>`)}
  </form>`;
}

// Pasted images, as the TUI chat's ^V: the server saves each through the TUI's
// own store and answers its absolute path. The draft shows the label
// "[Image #N]" and sends the wire token '[Image #N: "/abs/path"]'. The page
// holds each image as { n, path, at }: `at` is where its label starts in the
// draft, so only the label the page put in is an image; one typed by hand is text.
const IMAGE_MAX = 20 * 1024 * 1024;
const IMAGE_SLOTS = 32;
// The images a pick or a drop takes. The server keeps PNG only, so a PNG goes
// up as it is and the page draws any other on a canvas and sends that PNG.
const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

function imageLabel(n) {
  return "[Image #" + n + "]";
}

function labelEnd(image) {
  return image.at + imageLabel(image.n).length;
}

// The held images after one edit turned `prev` into `next`, with the caret at
// `caret` after it. The edit is one replaced range that ends at the caret or,
// when the text after the caret is not the old text's end, at the longest
// common end. An image before the range stays, one after it moves with it,
// and one the range touches is released, as is one whose label is not there.
function moveImages(held, prev, next, caret) {
  let tail = next.length - caret;
  if (!(tail >= 0 && tail <= prev.length && prev.endsWith(next.slice(caret)))) {
    tail = 0;
    while (
      tail < prev.length &&
      tail < next.length &&
      prev[prev.length - 1 - tail] === next[next.length - 1 - tail]
    ) {
      tail += 1;
    }
  }
  const most = Math.min(prev.length, next.length) - tail;
  let from = 0;
  while (from < most && prev[from] === next[from]) {
    from += 1;
  }
  const to = prev.length - tail;
  const shift = next.length - prev.length;
  const kept = [];
  const released = [];
  for (const image of held) {
    let moved = null;
    if (labelEnd(image) <= from) {
      moved = image;
    } else if (image.at >= to) {
      moved = { n: image.n, path: image.path, at: image.at + shift };
    }
    if (moved && next.startsWith(imageLabel(moved.n), moved.at)) {
      kept.push(moved);
    } else {
      released.push(image);
    }
  }
  return { kept, released };
}

// The text as sent: each held image's label, where the page put it, as its
// wire token. Any other "[Image #N]" stays text.
function wired(text, held) {
  let out = text;
  for (const image of [...held].sort((a, b) => b.at - a.at)) {
    if (out.startsWith(imageLabel(image.n), image.at)) {
      const wire = "[Image #" + image.n + ': "' + image.path + '"]';
      out = out.slice(0, image.at) + wire + out.slice(labelEnd(image));
    }
  }
  return out;
}

// Ask the server to remove an image the draft let go of before a send.
function dropImage(path) {
  api("paste/drop", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ path }),
  }).catch(() => {});
}

// A picked or dropped image as the PNG the server keeps: a PNG as it is, a
// JPEG, a GIF (its first frame) or a WebP drawn on a canvas and read back as
// a PNG. Null when the browser cannot read it or cannot make the PNG.
async function asPng(file) {
  if (file.type === "image/png") {
    return file;
  }
  let bitmap = null;
  try {
    bitmap = await createImageBitmap(file);
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    const paint = canvas.getContext("2d");
    if (!paint) {
      return null;
    }
    paint.drawImage(bitmap, 0, 0);
    return await new Promise((done) => canvas.toBlob(done, "image/png"));
  } catch (_) {
    return null;
  } finally {
    if (bitmap) {
      bitmap.close();
    }
  }
}

// Whether a drag carries files. A text drag carries none, so its drop stays
// the browser's own.
function carriesFiles(event) {
  const data = event.dataTransfer;
  return Boolean(data) && Array.from(data.types || []).includes("Files");
}

// The paperclip of Attach image, drawn here: four lines of one clip, tilted.
const CLIP =
  "M17 8v8a5 5 0 0 1-10 0V6a3.5 3.5 0 0 1 7 0v10a1.75 1.75 0 0 1-3.5 0V8";

// The composer's placeholder. Every proven route is to the chat the page calls
// ae: one whose seat and session share a name reads "Message ae", one whose
// names differ names both ("Message main in aeweb"). Without a proven route it
// says why nothing can be sent.
function addressee(route) {
  if (!route) return NO_ROUTE;
  return route.to === route.seat ? "Message ae" : "Message " + route.seat + " in " + route.to;
}

// The board row a composer draft selects, or null. A draft is a selection only
// when a topic tag is in force, it holds no image, its whole text is `D<n>`, one
// space and the number `<k>` of an option, and the current board has the decision
// `D<n>` with numbered choices that offer `<k>` and name this topic among its
// tags. Every other draft, a near miss included, is no selection.
function selectionRow(sent, held, tag, decide) {
  const found = /^(D[1-9][0-9]*) ([1-9][0-9]*)$/.exec(sent);
  if (!tag || held.length > 0 || !found || !Array.isArray(decide)) {
    return null;
  }
  const row = decide.find((one) => one.item === found[1]);
  if (!row || !row.choices || !Array.isArray(row.tags) || !row.tags.includes(tag)) {
    return null;
  }
  return row.choices.options.some((one) => String(one.n) === found[2]) ? row : null;
}

// The lines ae web keeps, read again after each answered poll, so a signed-out
// tab asks for none. `skip` is the draft the composer itself shows.
function KeptLines({ tick, skip }) {
  const [rows, setRows] = useState([]);
  const [cleared, setCleared] = useState(0);
  useEffect(() => {
    if (tick) {
      api("lines")
        .then(async (answer) => answer.status === 200 && setRows((await answer.json()).lines))
        .catch(() => {});
    }
  }, [tick, cleared]);
  const clear = (name) =>
    api("clear", posted({ line: name })).then(() => setCleared((count) => count + 1), () => {});
  const shown = rows.filter((row) => !skip || row.nonce !== skip);
  return html`<ul class="kept" data-role="kept">
        ${shown.map(
          (row) => html`<li key=${row.line} data-role="kept-line">
            <span class="mute sm">${row.at ? when(row.at * 1000) : ""}</span> <span>${row.text}</span>
            <span class="mute sm">${plainly(row.words)}</span>
            ${row.state === "kept" || row.state === "unreadable"
              ? html`<button type="button" class="dq-btn" data-action="clear" onClick=${() => clear(row.line)}>Clear</button>`
              : html`<${WaitControls} note=${row} />`}
          </li>`,
        )}
  </ul>`;
}

// ---------------------------------------------------------------------------
// The owner's composer. One draft id (nonce) per draft, and one attempt per
// draft id: the exact body first posted (text, route and id) is posted again
// verbatim on every retry and every later check until an answer settles it,
// so the server carries a draft at most once and a check always finds its
// receipt. While an attempt is open the draft cannot change.
//
// With the topic `slug` selected, a draft is sent as `#<slug>: <text>` and the chip
// shows the tag. Removing it sends this one draft untagged. While an attempt is
// made or open, the chip shows the tag that attempt carries. One draft is the
// exception: an exact selection of an option of a decision of this topic (see
// `selectionRow`) is sent as the bare line `D<n> <k>` with the decision's bind,
// the same line the answer controls send, because a tagged line is ordinary
// conversation and no target can prove it as a board answer.
//
// A draft belongs to the topic it was typed in, "" for All: selecting another
// topic shows that one's draft. A draft whose topic is gone or was closed goes
// to All.
function Composer({ route, slug, desk, news, steer, tick, signedOut }) {
  const [saved] = useState(storedDraft);
  const [text, setText] = useState(saved.text);
  // Whose draft is on screen, and whether it goes without its tag. The ref is the
  // owner at once: one render can change the topic and the board together.
  const [home, setHome] = useState(saved.home);
  const owner = useRef(saved.home);
  const [untag, setUntag] = useState(saved.untag);
  // The topics whose draft was moved to All.
  const [moved, setMoved] = useState([]);
  // Whether its topic was closed when the draft was begun; the other drafts.
  const shut = useRef(saved.shut);
  const parked = useRef(new Map(saved.drafts));
  const [sending, setSending] = useState(false);
  const [attempt, setAttempt] = useState(saved.body);
  const [carried, setCarried] = useState(saved.tag);
  const [note, setNote] = useState(() => (saved.body ? line("error", MAY_LAND) : null));
  // Whether ae web holds this draft: the tab then keeps no copy of it.
  const accepted = useRef(false);
  const [pasting, setPasting] = useState(false);
  const [dropping, setDropping] = useState(false);
  const box = useRef(null);
  const picker = useRef(null);
  // How many elements of the composer a file drag is inside: entering a child
  // counts before leaving its parent, so the drop state never flickers.
  const depth = useRef(0);
  // Set before the first await of a send, so two Enters before a redraw make one attempt.
  const busy = useRef(false);
  // The images this draft holds ({ n, path, at }), the draft text their
  // places refer to, and whether an image is being saved.
  const held = useRef(saved.images);
  const shown = useRef(saved.text);
  const saving = useRef(false);
  const frozen = sending || Boolean(attempt);
  const decide = desk ? desk.decide : [];
  const tag = untag ? "" : home;
  const chip = frozen ? carried : tag;
  const ready = Boolean(attempt || (route && text.trim() && !pasting));
  // Whether the draft takes a picked or dropped image now: as Send, it does
  // not while a send is open, without a route or while an image is saved.
  const takes = !frozen && Boolean(route) && !pasting;

  // The draft on screen follows the selected topic, once no send or image save is open.
  useLayoutEffect(() => {
    if (home === slug || frozen || pasting) {
      return;
    }
    if (text || held.current.length) {
      parked.current.set(home, {
        text, images: held.current, untag, shut: shut.current, accepted: accepted.current,
      });
    }
    const next = parked.current.get(slug) || NO_DRAFT;
    parked.current.delete(slug);
    held.current = next.images;
    shown.current = next.text;
    accepted.current = next.accepted;
    shut.current = next.shut;
    owner.current = slug;
    setText(next.text);
    setUntag(next.untag);
    setHome(slug);
    // A note that stays on screen over another draft names its own topic.
    setNote((now) => (now && now.about === undefined ? { ...now, about: home } : now));
  }, [slug, frozen, pasting]);

  useLayoutEffect(() => {
    // The All draft on screen takes no moved text while its send or an image
    // save is open: the receipt would clear that text with its own.
    if (!desk || (!owner.current && (frozen || pasting))) {
      return;
    }
    for (const [from, draft] of [...parked.current]) {
      const row = deskRow(desk, from);
      // A row that says closed is proof; a missing one only on a board read whole.
      const lost = row ? row.state === "closed" && !draft.shut : !desk.gaps?.length;
      if (!from || !lost) {
        continue;
      }
      parked.current.delete(from);
      const all = owner.current
        ? parked.current.get("") || NO_DRAFT
        : { ...NO_DRAFT, text: shown.current, images: held.current };
      const whole = joined(all, draft);
      if (owner.current) {
        parked.current.set("", whole);
      } else {
        held.current = whole.images;
        shown.current = whole.text;
        accepted.current = false;
        setText(whole.text);
      }
      setMoved((list) => [...list, from]);
    }
  }, [desk, home, frozen, pasting]);

  useEffect(() => {
    const unheld = !accepted.current && (text || attempt);
    const drafts = [...parked.current].filter(([, draft]) => !draft.accepted);
    keepDraft(unheld || drafts.length
      ? {
        text: unheld ? text : "", body: unheld ? attempt : "", tag: carried,
        images: unheld ? held.current : [], home, untag, shut: shut.current, drafts,
      }
      : null);
  }, [text, attempt, note, home, untag, moved]);

  // The first key in the draft after a send clears a line that only reports: a
  // delivered receipt, or a wait that ended without an answer. A refused or
  // unknown receipt and an error stay, as each asks for something. Nothing is
  // cleared while a send is open: its wait line is the only sign of it.
  const typed = () => {
    if (!frozen && !busy.current) {
      setNote((now) => (now && (now.kind === "sent" || now.kind === "wait") ? null : now));
    }
  };

  // Every edit of the draft, read from the field after it: the held images
  // move with the text, and one the edit touched is released and removed.
  const edit = (field) => {
    accepted.current = false;
    typed();
    const next = field.value;
    if (!shown.current) {
      shut.current = Boolean(desk && deskRow(desk, home)?.state === "closed");
    }
    const { kept, released } = moveImages(held.current, shown.current, next, field.selectionEnd);
    held.current = kept;
    shown.current = next;
    setText(next);
    for (const image of released) {
      dropImage(image.path);
    }
  };

  // A receipt settles the attempt. A refused draft stays to be edited and
  // sent as a new one; one that was sent or may have landed leaves the
  // composer, so it is not sent twice.
  const settle = (receipt) => {
    const said = receiptNote(receipt);
    // A refused line stays in the box, and the server may hold it no more.
    accepted.current = accepted.current && said.kind !== "refused";
    setAttempt("");
    setNote(said);
    if (said.kind !== "refused") {
      // A sent image stays on disk: the seat reads it by its path.
      held.current = [];
      shown.current = "";
      setText("");
      setUntag(false);
      if (!home) {
        setMoved([]);
      }
    }
  };

  // The open attempt, or a new one for the draft as it stands.
  const begin = async () => {
    if (attempt) {
      return attempt;
    }
    if (!route || !text.trim()) {
      return "";
    }
    const sent = wired(text, held.current);
    const pick = selectionRow(sent, held.current, tag, decide);
    // An answered decision is changed by the bare line, which takes no bind.
    const made = pick
      ? await draft(route, sent, pick.answered ? undefined : { item: pick.item, bind: pick.bind })
      : await draft(route, tag ? "#" + tag + ": " + sent : sent);
    if (!made.body) {
      setNote(made.note);
      return "";
    }
    setAttempt(made.body);
    return made.body;
  };

  const send = async () => {
    if (busy.current || sending || !ready) {
      return;
    }
    busy.current = true;
    if (!attempt) {
      accepted.current = false;
      setCarried(tag);
    }
    setSending(true);
    setNote(line("wait", attempt ? "asking again" : "sending"));
    try {
      const body = await begin();
      if (!body) {
        return;
      }
      const done = await carry(body, (said) => {
        accepted.current = accepted.current || Boolean(said.kept);
        setNote(said);
      });
      if (done.receipt) {
        settle(done.receipt);
        return;
      }
      // A refusal of this very body settles the attempt with nothing sent, so
      // the draft can be edited again. Any other end leaves it open to be
      // asked again, because it may have carried.
      if (done.spent) {
        setAttempt("");
      }
      setNote(done.note);
    } catch (_) {
      // Only the making of a new draft fails this way: nothing was posted.
      setNote(line("error", UNREACHABLE + "; nothing was sent, Send tries again"));
    } finally {
      busy.current = false;
      setSending(false);
    }
  };

  // A paste that carries an image is the image, also when it carries text.
  // Its first image is saved and its label put in at the caret, with a space
  // where the neighbour is not one. A refusal leaves the draft as it was. A
  // paste without an image is the browser's own. One image is saved at a time.
  const onPaste = (event) => {
    const data = event.clipboardData;
    const item = Array.from((data && data.items) || []).find(
      (each) => each.kind === "file" && each.type.startsWith("image/"),
    );
    const file = item ? item.getAsFile() : null;
    if (!file) {
      return;
    }
    event.preventDefault();
    if (frozen || saving.current) {
      return;
    }
    if (held.current.length >= IMAGE_SLOTS) {
      setNote(line("error", "draft already holds " + IMAGE_SLOTS + " attachments"));
      return;
    }
    if (file.size > IMAGE_MAX) {
      setNote(line("error", "clipboard image over 20 MiB"));
      return;
    }
    hold(() => attach(file));
  };

  // One paste, pick or drop at a time: `work` runs while the draft saves.
  const hold = async (work) => {
    saving.current = true;
    setPasting(true);
    try {
      await work();
    } finally {
      saving.current = false;
      setPasting(false);
    }
  };

  // Save one image and put its label in at the caret. True once it is in the draft.
  const attach = async (file) => {
    try {
      const answer = await api("paste", {
        method: "POST",
        headers: { "Content-Type": "image/png" },
        body: file,
      });
      if (answer.status !== 200) {
        setNote(line("error", answer.status === 401 ? NO_SESSION : await refusal(answer)));
        return false;
      }
      const saved = await answer.json();
      const path = saved && typeof saved.path === "string" ? saved.path : "";
      const field = box.current;
      if (!path.startsWith("/") || !field) {
        setNote(line("error", "ae web gave no image path"));
        return false;
      }
      // N counts on from the highest image the draft holds, as in the TUI.
      const n = held.current.reduce((top, image) => Math.max(top, image.n), 0) + 1;
      const value = field.value;
      const start = field.selectionStart;
      const end = field.selectionEnd;
      const gap = (ch) => ch !== undefined && ch !== " " && ch !== "\n";
      const lead = gap(value[start - 1]) ? " " : "";
      field.setRangeText(lead + imageLabel(n) + (gap(value[end]) ? " " : ""), start, end, "end");
      edit(field);
      held.current = [...held.current, { n, path, at: start + lead.length }];
      return true;
    } catch (_) {
      setNote(line("error", UNREACHABLE));
      return false;
    }
  };

  // Picked or dropped files, one after another, each its own image at the
  // caret; the draft has the focus again after them. A refused file leaves its
  // note and the files after it still go in: an image sets no note, so the
  // note left names a file that is not in the draft. A full draft or a failed
  // save ends the batch.
  const attachFiles = async (files) => {
    if (frozen || !route || saving.current) {
      return;
    }
    await hold(async () => {
      for (const file of files) {
        if (!IMAGE_TYPES.includes(file.type)) {
          setNote(line("error", file.name + " is not a PNG, JPEG, GIF or WebP image"));
          continue;
        }
        if (held.current.length >= IMAGE_SLOTS) {
          setNote(line("error", "draft already holds " + IMAGE_SLOTS + " attachments"));
          return;
        }
        const png = await asPng(file);
        if (!png) {
          setNote(line("error", file.name + " could not be read as an image"));
          continue;
        }
        if (png.size > IMAGE_MAX) {
          setNote(line("error", file.name + " is over 20 MiB as a PNG"));
          continue;
        }
        if (!(await attach(png))) {
          return;
        }
      }
    });
    if (box.current) {
      box.current.focus();
    }
  };

  const onPick = (event) => {
    const input = event.currentTarget;
    const files = Array.from(input.files || []);
    // Cleared, so picking the same file again is a change too.
    input.value = "";
    attachFiles(files);
  };

  // A drag that carries files over the composer: while the draft takes an
  // image the drop is a copy and the form shows `data-drop`; otherwise the
  // drop is turned down. Either way the browser never opens the file. A drag
  // without files is left to the browser.
  const onDrag = (event) => {
    if (!carriesFiles(event)) {
      return;
    }
    event.preventDefault();
    event.dataTransfer.dropEffect = takes ? "copy" : "none";
    if (event.type === "dragenter") {
      depth.current += 1;
    }
    setDropping(takes);
  };

  const onDragLeave = (event) => {
    if (!carriesFiles(event)) {
      return;
    }
    depth.current = Math.max(0, depth.current - 1);
    if (depth.current === 0) {
      setDropping(false);
    }
  };

  const onDrop = (event) => {
    if (!carriesFiles(event)) {
      return;
    }
    event.preventDefault();
    depth.current = 0;
    setDropping(false);
    if (takes) {
      attachFiles(Array.from(event.dataTransfer.files));
    }
  };

  // A file dropped anywhere else on the page would open in the tab and lose
  // the draft, so a file drag nothing took is turned down there.
  useEffect(() => {
    const refuse = (event) => {
      if (!event.defaultPrevented && carriesFiles(event)) {
        event.preventDefault();
        event.dataTransfer.dropEffect = "none";
      }
    };
    window.addEventListener("dragover", refuse);
    window.addEventListener("drop", refuse);
    return () => {
      window.removeEventListener("dragover", refuse);
      window.removeEventListener("drop", refuse);
    };
  }, []);

  // A label is one unit: Backspace at its end and Delete at its start erase it
  // whole, Left and Right pass it whole, and a caret put inside it moves to its end.
  const unitKey = (event) => {
    const field = event.currentTarget;
    const plain = !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey;
    const erase = event.key === "Backspace" || event.key === "Delete";
    const walk = event.key === "ArrowLeft" || event.key === "ArrowRight";
    if (!plain || !(erase || walk) || field.selectionStart !== field.selectionEnd) {
      return false;
    }
    const back = event.key === "Backspace" || event.key === "ArrowLeft";
    const at = field.selectionStart;
    const image = held.current.find((each) => (back ? labelEnd(each) : each.at) === at);
    if (!image) {
      return false;
    }
    event.preventDefault();
    if (walk) {
      const to = back ? image.at : labelEnd(image);
      field.setSelectionRange(to, to);
    } else if (!field.readOnly) {
      field.setRangeText("", image.at, labelEnd(image), "end");
      edit(field);
    }
    return true;
  };

  const snap = (event) => {
    const field = event.currentTarget;
    const at = field.selectionStart;
    if (at === field.selectionEnd) {
      const image = held.current.find((each) => each.at < at && at < labelEnd(each));
      if (image) {
        field.setSelectionRange(labelEnd(image), labelEnd(image));
      }
    }
  };

  // Enter sends; Alt+Enter and Shift+Enter start a new line, as does Return on a
  // touch screen's keyboard. Shift+Enter and that Return are the textarea's own;
  // Alt+Enter has no portable default, so the break is put in here. Any key but a
  // lone modifier counts as typed, before an Enter sends.
  const onKeyDown = (event) => {
    if (!MODIFIERS.has(event.key)) {
      typed();
    }
    if (unitKey(event)) {
      return;
    }
    const asks = enterKey(event);
    if (asks === "send" && !touchKeyboard()) {
      event.preventDefault();
      send();
    } else if (asks === "newline" && event.altKey) {
      event.preventDefault();
      const field = event.currentTarget;
      if (!field.readOnly) {
        field.setRangeText("\n", field.selectionStart, field.selectionEnd, "end");
        edit(field);
      }
    }
  };

  // The turns that arrived while the chat is scrolled up (see Stream): one
  // button over the chat's bottom edge, its first stop before the draft. A mouse
  // press leaves the focus where it was; a press from the keyboard leaves it
  // in the draft, as the button goes away.
  const jumpNew = (event) => {
    const keyboard = document.activeElement === event.currentTarget;
    news.show();
    if (keyboard && box.current) {
      box.current.focus({ preventScroll: true });
    }
  };

  // The draft's rows: one per line, at least 1 and at most 8, for a browser
  // that cannot size the box to its text; the style sheet caps the height.
  const rows = Math.min(8, text.split("\n").length);

  return html`<form
    class="composer"
    data-drop=${dropping ? "" : undefined}
    onSubmit=${(event) => {
      event.preventDefault();
      send();
    }}
    onDragEnter=${onDrag}
    onDragOver=${onDrag}
    onDragLeave=${onDragLeave}
    onDrop=${onDrop}
  >
    ${news
      ? html`<button
          type="button"
          class="jump"
          data-role="jump-new"
          aria-label=${(news.count === 1 ? "1 new turn" : news.count + " new turns") + ", show the newest"}
          onMouseDown=${(event) => event.preventDefault()}
          onClick=${jumpNew}
        >${"↓ " + news.count + " new"}</button>`
      : null}
    <${KeptLines} tick=${tick} skip=${attempt ? draftNonce(attempt) : ""} />
    ${note
      ? html`<p class=${"receipt k-" + note.kind} role="status" title=${idTip(note)}>
          ${note.about !== undefined && note.about !== home ? (note.about ? "#" + note.about : "All") + " · " : null}${
          note.label ? html`<b>${note.label}</b>${note.words ? " " : ""}` : null}${note.words}
          ${idShown(note) ? html` <span class="mute sm">${note.id}</span>` : null}
        </p>
        ${note.nonce ? html`<${WaitControls} note=${note} />` : null}`
      : null}
    ${!home && text ? moved.map((from) => html`<p class="steer" data-role="draft-moved" role="status" key=${from}>
      Your draft for #${from} moved to All: that topic is closed or gone.</p>`) : null}
    ${steer ? html`<p class="steer" data-role="steer" role="status">${steer}</p>` : null}
    <div class="bar" data-role="composer-bar">
      ${chip
        ? html`<span class="tag-chip" data-role="tag-chip" data-slug=${chip}>
            <span class="tag-name" title=${"#" + chip}>#${chip}</span>
            <button
              type="button"
              data-action="untag"
              aria-label=${"Send without #" + chip}
              disabled=${frozen}
              onMouseDown=${(event) => event.preventDefault()}
              onClick=${() => setUntag(true)}
            >×</button>
          </span>`
        : null}
      <textarea
        ref=${box}
        name="draft"
        rows=${rows}
        aria-label="Message to ae"
        placeholder=${signedOut ? NO_SESSION : addressee(route)}
        value=${text}
        readOnly=${frozen}
        onInput=${(event) => edit(event.currentTarget)}
        onKeyDown=${onKeyDown}
        onKeyUp=${snap}
        onClick=${snap}
        onSelect=${snap}
        onPaste=${onPaste}
      ></textarea>
      <button type="submit" class="send" disabled=${sending || !ready}
        aria-label=${!sending && !attempt && chip ? "Send to #" + chip : null}>
        ${sending ? "Sending" : attempt ? againLabel(note) : "Send"}
      </button>
      <button
        type="button"
        class="attach"
        data-action="attach"
        aria-label="Attach image"
        title="Attach image"
        disabled=${!takes}
        onMouseDown=${(event) => event.preventDefault()}
        onClick=${() => picker.current && picker.current.click()}
      >
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
          <path
            d=${CLIP}
            transform="rotate(45 12 12)"
            fill="none"
            stroke="currentColor"
            stroke-width="1.6"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>
    </div>
    <input
      ref=${picker}
      type="file"
      name="attach-images"
      data-role="attach-input"
      accept=${IMAGE_TYPES.join(",")}
      multiple
      hidden
      onChange=${onPick}
    />
  </form>`;
}


// The Revisit line: one quiet topic by name with its next step, on the All
// tab. Next cycles through the quiet topics in the order the server sends.
function Revisit({ entry, count, next, open, walk }) {
  return html`<div class="revisit" data-slug=${entry.slug}>
    <div class="hd">
      <span>Revisit</span>
      ${count > 1 ? html`<button class="link rv-next" onClick=${next}>Next →</button>` : null}
    </div>
    <div class="nm">${entry.title || entry.slug}</div>
    ${entry.line ? html`<p class="ln">${entry.line}</p>` : null}
    <p class="meta" title=${entry.reviewed}>reviewed ${when(entry.reviewed)}</p>
    <div class="acts">
      <button class="link rv-open" onClick=${() => open(entry.slug)}>Open topic</button>
      <button class="link rv-walk" onClick=${walk}>Walk the quiet topics (${count})</button>
    </div>
  </div>`;
}

// The same line above the chat on a narrow screen.
function Strip({ entry, count, next, open }) {
  return html`<div class="pq" data-slug=${entry.slug}>
    <button class="link rv-open" onClick=${() => open(entry.slug)}>Revisit · ${entry.title || entry.slug}</button>
    ${count > 1 ? html`<button class="link rv-next" onClick=${next}>Next →</button>` : null}
  </div>`;
}

// The page owns the rules of a closing reason; the server serves only its
// longest length. Once trimmed it is one line of 1 to `max` Unicode scalar
// values with no control character and no line break, so a verdict is never
// two chat lines. Every input is checked.
const REASON_BAD = /[\p{Cc}\p{Zl}\p{Zp}]/u;

function reasonProblem(text, max) {
  // The characters are checked before the trim, so a line break or control
  // character at either end is refused as it is anywhere else.
  if (REASON_BAD.test(text)) {
    return "One line only: no line break or control character.";
  }
  const trimmed = text.trim();
  if (!trimmed) {
    return "Write one line saying why it ends.";
  }
  const length = Array.from(trimmed).length;
  return length > max ? "At most " + max + " characters; this has " + length + "." : "";
}

// One read of a topic document: { slug, card, tag } for a fresh one, { slug,
// same } when `tag` still names the current one, { slug, gone } when the topic
// is no longer known and { slug, failed } with the reason when it could not be
// read. Never throws.
async function readTopic(slug, tag) {
  try {
    const headers = tag ? { "If-None-Match": tag } : {};
    const answer = await api("topic/" + slug, { headers });
    if (answer.status === 200) {
      return { slug, card: await answer.json(), tag: answer.headers.get("ETag") || "" };
    }
    if (answer.status === 304) {
      return { slug, same: true };
    }
    if (answer.status === 404) {
      return { slug, gone: true };
    }
    return { slug, failed: "ae web answered " + answer.status };
  } catch (_) {
    return { slug, failed: UNREACHABLE };
  }
}

const DONE = { keep: "kept", ask: "asked for a next step", close: "closed" };

// The walk through the quiet topics, and with one entry the dialog that closes
// one topic from its card. A verdict is one owner chat line carried like a
// composer draft: the topic document supplies the line, the orchestrator turns
// it into a memo record, and the page never keeps a store of its own.
// A server receipt settles a step: sent and unknown are both final (the server
// never carries that draft again), a refusal leaves the step to be tried again
// as a new draft. Only a carry without any receipt keeps the dialog from being
// dismissed; reloading the page is the one other way out.
function Walk({ walk, route, state, stop }) {
  const entries = walk.entries;
  const single = walk.single;
  const [at, setAt] = useState(0);
  const [log, setLog] = useState([]);
  const [phase, setPhase] = useState("idle");
  const [note, setNote] = useState(null);
  const [refused, setRefused] = useState(false);
  const [closing, setClosing] = useState(single);
  const [reason, setReason] = useState("");
  const [pasted, setPasted] = useState("");
  const [doc, setDoc] = useState(null);
  const attempt = useRef(null);
  const carrying = useRef(false);
  const last = useRef("keep");
  const held = useRef({ slug: "", value: "" });
  const keepBox = useRef(null);
  const reasonBox = useRef(null);
  const idleNow = useRef(true);
  const entry = entries[at] || null;
  const slug = entry ? entry.slug : "";
  const idle = phase === "idle";
  idleNow.current = idle;
  // A walk sends only to the orchestrator it was opened against. When the
  // route changed, nothing new is sent; an open attempt still checks its own
  // receipt, because its body names the route it was written for.
  const sendTo = walk.route;
  const stale = !sendTo || !route || route.id !== sendTo.id;

  // The topic document of this step, read again on every new snapshot.
  useEffect(() => {
    if (!slug) {
      return undefined;
    }
    let gone = false;
    const again = async () => {
      const read = await readTopic(slug, held.current.slug === slug ? held.current.value : "");
      if (gone || read.same) {
        return;
      }
      if (read.card) {
        held.current = { slug, value: read.tag };
      }
      // A failed read keeps the document already shown.
      setDoc((before) => (read.failed && before && before.slug === slug && before.card ? before : read));
    };
    again();
    return () => {
      gone = true;
    };
  }, [slug, state]);

  const loaded = Boolean(doc && doc.slug === slug);
  const card = loaded && doc.card ? doc.card : null;
  const verdict = card ? card.verdict : null;
  const eligible = Boolean(verdict) && (single || card.group === "quiet");
  const live = eligible && !stale && idle;
  const max = verdict ? verdict.reason_max : 200;
  const problem = reasonProblem(reason, max);
  const name = (card && card.fields.title && card.fields.title.value) || (entry && entry.title) || slug;

  // The dialog takes the focus when it opens, so that the page behind it
  // cannot act on a key, and gives the focus back to what opened it.
  useEffect(() => {
    const opener = document.activeElement;
    const box = document.querySelector(".walk");
    if (box) {
      box.focus();
    }
    return () => {
      if (opener && opener.isConnected && typeof opener.focus === "function") {
        opener.focus();
      }
    };
  }, []);

  // Focus goes to the first action once a step can take one.
  useEffect(() => {
    const target = closing ? reasonBox.current : keepBox.current;
    if (live && target) {
      target.focus();
    }
  }, [slug, live, closing]);

  // Escape stops the walk, and Tab stays inside it, while no carry is open.
  useEffect(() => {
    const onKey = (event) => {
      if (event.key === "Escape") {
        if (idleNow.current) {
          event.preventDefault();
          stop();
        }
        return;
      }
      if (event.key !== "Tab") {
        return;
      }
      const box = document.querySelector(".walk");
      if (!box) {
        return;
      }
      const items = Array.from(box.querySelectorAll("button:not(:disabled), input:not(:disabled)"));
      const at = items.indexOf(document.activeElement);
      if (!items.length) {
        event.preventDefault();
        box.focus();
      } else if (at < 0) {
        // Focus on the dialog box or outside the enabled items enters the cycle.
        event.preventDefault();
        items[event.shiftKey ? items.length - 1 : 0].focus();
      } else if (!event.shiftKey && at === items.length - 1) {
        event.preventDefault();
        items[0].focus();
      } else if (event.shiftKey && at === 0) {
        event.preventDefault();
        items[items.length - 1].focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [stop]);

  const next = (text) => {
    setLog((before) => before.concat(text));
    setNote(null);
    setRefused(false);
    setReason("");
    setPasted("");
    setClosing(single);
    setPhase("idle");
    setAt((now) => now + 1);
  };

  // A receipt settles the step.
  const finish = (sent, receipt) => {
    const shown = receiptNote(receipt);
    attempt.current = null;
    if (shown.kind === "refused") {
      setNote(shown);
      setRefused(true);
      setPhase("idle");
      return;
    }
    if (single && shown.kind === "sent") {
      // The dialog goes, and its card keeps what happened.
      stop({ slug, text: "Closing line for #" + slug + " delivered." });
      return;
    }
    const words =
      shown.kind === "sent"
        ? sent.name + ": " + DONE[sent.kind] + (sent.kind === "close" ? ": " + sent.reason : "") + ", delivered"
        : sent.name + ": " + shown.words;
    next(words);
  };

  // The open attempt carried, or carried again with the same body and id.
  const carryOpen = async () => {
    const sent = attempt.current;
    setPhase("pending");
    setNote(line("wait", "sending"));
    const done = await carry(sent.body, setNote);
    if (done.receipt) {
      finish(sent, done.receipt);
      return;
    }
    if (done.spent) {
      attempt.current = null;
    }
    setNote(done.note);
    setRefused(Boolean(done.spent));
    setPhase(done.spent ? "idle" : "noanswer");
  };

  // One press owns the walk from its first step to its result: a second press
  // before the page redraws does nothing, so no two drafts are made and no two
  // carries of one draft id race to different endings.
  const pressed = async (run) => {
    if (carrying.current) {
      return;
    }
    carrying.current = true;
    try {
      await run();
    } finally {
      carrying.current = false;
    }
  };
  const checkOpen = () => pressed(carryOpen);
  const act = (kind) => pressed(() => actOnce(kind));

  // Check the topic once more, then send the verdict as a new draft.
  const actOnce = async (kind) => {
    if (!live || (kind === "close" && problem)) {
      return;
    }
    last.current = kind;
    setPhase("pending");
    setRefused(false);
    setNote(line("wait", "checking the topic"));
    const fresh = await readTopic(slug, "");
    if (!fresh.failed) {
      setDoc(fresh);
    }
    const lines = fresh.card ? fresh.card.verdict : null;
    if (!lines || (!single && fresh.card.group !== "quiet")) {
      setNote(fresh.failed ? line("error", fresh.failed) : null);
      setPhase("idle");
      return;
    }
    const text = kind === "close" ? lines.close + reason.trim() : lines[kind];
    let made;
    try {
      made = await draft(sendTo, text);
    } catch (_) {
      made = { note: line("error", UNREACHABLE) };
    }
    if (!made.body) {
      setNote(made.note);
      setPhase("idle");
      return;
    }
    attempt.current = { body: made.body, kind, name, reason: reason.trim() };
    await carryOpen();
  };

  const skip = () => {
    if (idle) {
      next(name + ": skipped, " + (card ? "no longer quiet" : "not readable"));
    }
  };

  const onReason = (event) => {
    setReason(event.currentTarget.value);
    setPasted("");
  };
  const onPaste = (event) => {
    if (refusesPaste(event)) {
      setPasted(PASTE_REFUSED);
    }
  };
  const onReasonKey = enterSends(() => {
    if (!problem) {
      act("close");
    }
  });
  const dismiss = (event) => {
    if (event.target === event.currentTarget && idle) {
      stop();
    }
  };

  const doneList = html`<ul class="w-done">${log.map((text, each) => html`<li key=${each}>${text}</li>`)}</ul>`;
  let body;
  if (!entry) {
    body = html`<h2>${single ? "Closing line" : log.length ? "Walk done" : "No quiet topic is left to review"}</h2>
      ${log.length ? doneList : null}
      <p class="mute sm">Each line sent shows under Owed to you until the orchestrator answers.</p>
      <div class="w-acts"><button class="btn pri w-end" onClick=${stop}>Back to the chat</button></div>`;
  } else {
    const why = !loaded
      ? null
      : doc.gone
        ? (single ? "#" + slug + " is gone." : "No longer quiet: #" + slug + " is gone.")
        : doc.failed
          ? "Cannot read #" + slug + ": " + doc.failed
          : !eligible
            ? card.waits.length && card.group !== "needs_you"
              ? (single ? "This topic cannot be closed now: it" : "No longer quiet: it") +
                (card.waits.every((wait) => answered(wait, state?.desk?.decide))
                  ? " still has an answered decision."
                  : " waits for a reply.")
              : (single ? "This topic cannot be closed now: it is " : "No longer quiet: it is now ") +
                (GROUPS[card.group] || card.group) + "."
            : null;
    body = html`${single
        ? null
        : html`<div class="w-step mute sm">Quiet topic ${at + 1} of ${entries.length}</div>
            <div class="steps">${entries.map((_, each) => html`<i key=${each} class=${each <= at ? "on" : ""}></i>`)}</div>`}
      ${!loaded ? html`<p class="w-wait mute">Reading #${slug}.</p>` : html`<h2 class="nm">${name}</h2>`}
      ${card
        ? html`<p class="sub mute sm">#${slug} · ${GROUPS[card.group] || card.group} · reviewed ${when(card.reviewed)}</p>
            ${[["what", "What"], ["last", "Last"], ["next", "Next"]]
              .filter(([key]) => card.fields[key])
              .map(([key, label]) => html`<div class="fld" key=${key}><h3>${label}</h3><p class="raw">${card.fields[key].value}</p></div>`)}`
        : null}
      ${why ? html`<p class="w-gone">${why}</p>` : null}
      ${stale && loaded
        ? html`<p class="w-hint mute sm">${route && sendTo ? "The orchestrator changed since this opened: stop, then open it again." : NO_ROUTE + "."}</p>`
        : null}
      ${note ? html`<p class="w-note" role="status">${note.words}</p>` : null}
      ${refused && note && note.words.startsWith("cap-full")
        ? html`<p class="w-hint mute sm">The walk waits here: answer or withdraw one open ask, then press Try again.</p>`
        : null}
      <div class="w-acts">
        ${eligible && !closing
          ? html`<button class="btn" data-walk="keep" ref=${keepBox} disabled=${!live} onClick=${() => act("keep")}>
                Keep<small>Still wanted. It stays, and the review time moves to now.</small>
              </button>
              <button class="btn" data-walk="ask" disabled=${!live} onClick=${() => act("ask")}>
                Ask for a next step<small>Sends one chat line to the orchestrator.</small>
              </button>
              <button class="btn" data-walk="close" disabled=${!live} onClick=${() => setClosing(true)}>
                Close with one line<small>It leaves the list. The line stays under Closed.</small>
              </button>`
          : null}
        ${eligible && closing
          ? html`<label class="w-field">Closing line
                <input
                  class="reason"
                  type="text"
                  name="reason"
                  ref=${reasonBox}
                  placeholder="Why it ends, in one line"
                  value=${reason}
                  disabled=${!idle}
                  onInput=${onReason}
                  onPaste=${onPaste}
                  onKeyDown=${onReasonKey}
                />
              </label>
              <p class="w-hint mute sm" role="status">${pasted || problem}</p>
              <button class="btn pri w-closeok" disabled=${!live || Boolean(problem)} onClick=${() => act("close")}>Close the topic</button>
              <button class="link w-undo" disabled=${!idle} onClick=${single ? stop : () => setClosing(false)}>${single ? "Cancel" : "Back"}</button>`
          : null}
        ${refused ? html`<button class="btn w-retry" disabled=${!live || (last.current === "close" && Boolean(problem))} onClick=${() => act(last.current)}>Try again</button>` : null}
        ${phase === "noanswer" ? html`<button class="btn w-check" onClick=${checkOpen}>${againLabel(note)}</button>` : null}
        ${loaded && !eligible && !single ? html`<button class="link w-skip" disabled=${!idle} onClick=${skip}>Skip</button>` : null}
        <button class="link w-stop" disabled=${!idle} onClick=${stop}>Stop</button>
      </div>
      ${log.length ? doneList : null}`;
  }
  return html`<div class="walk-back" onClick=${dismiss}>
    <div
      class="walk"
      role="dialog"
      aria-modal="true"
      aria-label=${single ? "Close a topic" : "Walk the quiet topics"}
      data-carry=${phase}
      tabIndex="-1"
    >
      ${body}
    </div>
  </div>`;
}

function App() {
  const [state, setState] = useState(null);
  const lines = useLines(state);
  const [problem, setProblem] = useState("");
  // The polls ae web answered: the kept lines are read again after each.
  const [tick, setTick] = useState(0);
  const [fresh, setFresh] = useState(false);
  const signedOut = problem === NO_SESSION;
  const tag = useRef("");
  // The selected topic, "" for All; `shut`, its slug while it may stay selected
  // although closed with no row of its own ("" else; it lives in this page
  // only); the selected topic's card, that answer's tag; and what a narrow
  // screen shows, the chat or the panel.
  const [chosen, setChosen] = useState("");
  const [shut, setShut] = useState("");
  const [pins, writePin] = usePins();
  const [card, setCard] = useState(null);
  const [view, setView] = useState("chat");
  // Why the selected topic's last read failed, `null` after a good one; `lost`
  // marks a missing topic. A poll line says why any other read failed too, so
  // while one shows, such a note neither shows nor is kept for later.
  const [cardProblem, setCardProblem] = useState(null);
  // The turns the chat counted while scrolled up, and the way to them, for the
  // composer's button; `null` while there are none.
  const [news, setNews] = useState(null);
  const pollLine = useRef("");
  pollLine.current = problem;
  const cardTag = useRef("");
  // The selected topic's last read failed, though not for a missing topic: an
  // unchanged poll then asks again, by a new `retry`.
  const cardMissed = useRef(false);
  const [retry, setRetry] = useState(0);
  const desk = state && state.desk ? state.desk : null;
  const chosenRow = chosen ? deskRow(desk, chosen) : null;
  // A selected topic that lost its place shows All at once.
  const owed = owedItems(desk);
  const active = chosenRow && selectable(chosenRow, pins, shut, owed) ? chosen : "";
  const lists = desk ? sideGroups(desk, pins, state.chat.rows) : [];
  // What still needs the person: each decision to answer, each topic in state
  // `needs` that has none, and each dead seat.
  const asking = desk ? desk.decide.filter((row) => row.needs_you) : [];
  const loose = asking.filter((row) => row.tags.length === 0);
  const untagged = loose.length;
  const stated = desk
    ? desk.groups.flatMap((group) => group.rows).filter((row) => row.state === "needs" && !decides(row, owed)).length
    : 0;
  const dead = deadSeats(state && state.fleet);
  const needs = asking.length + stated + dead.total;
  const badge = () => (needs ? html` <span class="need-n" data-role="needs-count">${needs}</span>` : null);
  const book = useRef(null);
  book.current = book.current || newBook();
  if (state && book.current.state !== state) {
    admit(book.current, state);
  }
  // Find the first unread turn before opening the topic clears its count.
  const { counts, first } = state ? unreadCounts(book.current, state.chat.rows, active) : { counts: new Map() };
  if (active) {
    if (!document.hidden) {
      book.current.opened.set(active, book.current.round);
    }
    counts.delete(active);
  }
  // Stored after a change here; a store event of another tab is only read.
  const [, reread] = useState(0);
  const keepRead = useRef(null);
  keepRead.current = (write) => state && keepSeen(book.current, state.chat.rows, active, write);
  useEffect(() => void keepRead.current(true), [state, active, view]);
  useEffect(() => {
    const changed = (event) => {
      if (event.key === SEEN_KEY) {
        keepRead.current(false);
        reread((count) => count + 1);
      }
    };
    window.addEventListener("storage", changed);
    return () => window.removeEventListener("storage", changed);
  }, []);
  // The Revisit line's shown topic and the walk or close dialog.
  const [rv, setRv] = useState("");
  const [walk, setWalk] = useState(null);
  const quiet = (state && state.desk && state.desk.revisit) || [];
  // A shown topic that left the quiet list falls back to the first of it.
  const current = quiet.find((entry) => entry.slug === rv) || quiet[0] || null;
  // The fallback is committed as the selection only when the selection left
  // the list, so a topic that left and comes back does not take it back. The
  // updater reads the selection as it stands then: a Next press made before
  // this effect ran is kept, never overwritten with the value of an older render.
  const shownSlug = current ? current.slug : "";
  useEffect(() => {
    setRv((before) => (quiet.some((entry) => entry.slug === before) ? before : shownSlug));
  }, [shownSlug]);
  const nextRevisit = () => {
    if (current) {
      setRv(current.next);
    }
  };
  // What a closed dialog leaves on its card: the sent line of a single close.
  const [closed, setClosed] = useState(null);
  const stopWalk = useCallback((said) => {
    setWalk(null);
    if (said && typeof said.slug === "string" && typeof said.text === "string") {
      setClosed(said);
    }
  }, []);
  const startWalk = () => {
    if (quiet.length) {
      setWalk({
        entries: quiet.map((entry) => ({ slug: entry.slug, title: entry.title })),
        single: false,
        route: state.route,
      });
    }
  };
  const startClose = () => {
    if (card) {
      setClosed(null);
      const title = card.fields.title ? card.fields.title.value : null;
      setWalk({ entries: [{ slug: card.slug, title }], single: true, route: state ? state.route : null });
    }
  };
  const revisitProps = { entry: current, count: quiet.length, next: nextRevisit, walk: startWalk };

  const leave = () => {
    cardTag.current = "";
    setCard(null);
    setChosen("");
    setShut("");
  };
  // Selects a topic, "" for All, and shows the chat or the panel on a narrow
  // screen. A topic with no row of its own has one while it is selected.
  // Choosing the selected topic again keeps its card and its draft's tag: no new
  // snapshot would bring the card back.
  const open = (slug, shows) => {
    setCardProblem(null);
    if (slug !== chosen) {
      cardTag.current = "";
      setCard(null);
      setChosen(slug);
    }
    const row = deskRow(desk, slug);
    setShut(row && row.state === "closed" && !keeps(row, pins, owed) ? slug : "");
    setView(shows);
  };
  const selectTab = (slug) => open(slug, "chat");
  const openTopic = (slug) => open(slug, "panel");

  // Unpinning the selected topic leaves it open until another one is chosen, also
  // when it is closed and nothing else keeps it.
  const pinTab = (slug, pin) => {
    const next = writePin(slug, pin);
    const row = deskRow(desk, slug);
    if (next.includes(slug)) {
      setShut((before) => (before === slug ? "" : before));
    } else if (slug === active && row && row.state === "closed" && !keepsUnpinned(row, owed)) {
      setShut(slug);
    }
  };

  // A selected topic that lost its place is dropped for good, so it does not open
  // again by itself when it gets one back. Once the board or a pin keeps `shut`,
  // or it is no longer closed, it is forgotten, so a later close drops it like
  // any other topic.
  useEffect(() => {
    if (!desk) {
      return;
    }
    if (chosen && !active) {
      leave();
      return;
    }
    const row = shut ? deskRow(desk, shut) : null;
    if (row && (keeps(row, pins, owed) || row.state !== "closed")) {
      setShut("");
    }
  }, [state, pins]);

  // A poll line that comes up drops the note of a failed read: the line says
  // why, and the note does not come back when the line goes.
  useEffect(() => {
    if (problem) {
      setCardProblem((note) => (note && note.lost ? note : null));
    }
  }, [problem]);

  // The open card follows every new snapshot: it is read from the same one,
  // and again after an unchanged poll while its last read failed.
  useEffect(() => {
    if (!active) {
      cardMissed.current = false;
      return undefined;
    }
    let gone = false;
    // A read under way is not asked again: only one that failed is.
    cardMissed.current = false;
    // A good read clears the note of a failed one.
    const good = () => {
      setCardProblem(null);
    };
    // A missing topic shows All and says why.
    const lost = () => {
      leave();
      setCardProblem({ text: "#" + active + ": no such topic", lost: true });
    };
    // Any other failed read keeps the topic, its card and its draft's tag, and
    // says why until a read succeeds, unless a poll line already says why.
    const fail = (why) => {
      cardMissed.current = true;
      setCardProblem(pollLine.current ? null : { text: "#" + active + ": " + why, lost: false });
    };
    // A read with no answer in READ_MS is a failed one.
    const quit = new AbortController();
    const timer = setTimeout(() => quit.abort(), READ_MS);
    const read = async () => {
      try {
        const headers = cardTag.current ? { "If-None-Match": cardTag.current } : {};
        const answer = await api("topic/" + active, { headers, signal: quit.signal });
        if (gone) {
          return;
        }
        if (answer.status === 200) {
          const next = await answer.json();
          if (gone) {
            return;
          }
          cardTag.current = answer.headers.get("ETag") || "";
          setCard(next);
          good();
        } else if (answer.status === 304) {
          good();
        } else if (answer.status === 404) {
          lost();
        } else {
          fail("ae web answered " + answer.status);
        }
      } catch (_) {
        if (!gone) {
          fail("ae web is not reachable");
        }
      } finally {
        clearTimeout(timer);
      }
    };
    read();
    return () => {
      gone = true;
    };
  }, [active, state, retry]);

  useEffect(() => {
    let stopped = false;
    let timer = 0;
    // One poll at a time and one timer: a wake during a fetch asks for one
    // more poll right after it, so an older answer never lands last.
    let busy = false;
    let again = false;
    // No wake polls before the startup exchange settled: an anonymous 401
    // landing after it would clear the fresh session.
    let ready = false;
    // Signed out: a 401 said the session is gone, and the refusal that said it
    // already printed the owner a link. Nothing asks again, on the timer or on
    // a wake, until a code is redeemed in this tab; asking a listener that
    // refuses every request only prints it more links.
    let halted = false;
    let expiry;
    // Failed polls in a row: one blip shows nothing, the second says why. Any
    // answer from ae web, a 401 too, ends the run.
    let missed = 0;
    const failed = (why) => {
      setFresh(false);
      missed += 1;
      if (missed >= 2) {
        setProblem(why);
      }
    };
    // When ae web last answered: a poll that gets no answer says since when.
    let heard = new Date();
    const later = (ms) => {
      clearTimeout(timer);
      timer = setTimeout(poll, ms);
    };
    // One token for all the background reads and the first poll on return.
    let away = document.hidden ? {} : null;
    const poll = async () => {
      if (stopped || halted) {
        return;
      }
      if (busy) {
        again = true;
        return;
      }
      busy = true;
      clearTimeout(timer);
      // The secret this request carries: an answer for a secret that is no
      // longer the stored one (a code was redeemed meanwhile) says nothing
      // about the new session.
      const used = stored();
      try {
        const headers = tag.current ? { "If-None-Match": tag.current } : {};
        const answer = await api("state", { headers });
        heard = new Date();
        setTick((count) => count + (answer.status === 401 ? 0 : 1));
        if (answer.status === 401) {
          if (stored() === used) {
            keep("");
            tag.current = "";
            missed = 0;
            setProblem(NO_SESSION);
            halted = true;
          } else {
            // ae web answered, so this poll did not fail: the run of failed
            // polls starts again.
            missed = 0;
            again = true;
          }
        } else if (answer.status === 200) {
          const next = await answer.json();
          book.current.returned = away;
          tag.current = answer.headers.get("ETag") || "";
          missed = 0;
          setState(next);
          setProblem("");
        } else if (answer.status === 304) {
          missed = 0;
          setProblem("");
          // An unchanged snapshot reads no card: ask again for one whose
          // last read failed.
          if (cardMissed.current) {
            setRetry((count) => count + 1);
          }
        } else {
          failed("ae web answered " + answer.status);
        }
        if (!document.hidden && !again && (answer.status === 200 || answer.status === 304)) {
          away = null;
        }
        clearTimeout(expiry);
        setFresh(answer.status === 200 || answer.status === 304);
        expiry = setTimeout(() => setFresh(false), 15000);
      } catch (error) {
        setFresh(false);
        if (error.name === "TimeoutError") {
          setProblem("no answer from ae since " + heard.toTimeString().slice(0, 5));
        } else {
          failed("ae web is not reachable");
        }
      }
      busy = false;
      if (stopped) {
        return;
      }
      if (halted) {
        again = false;
      } else if (again) {
        again = false;
        later(0);
      } else {
        later(document.hidden ? HIDDEN_MS : VISIBLE_MS);
      }
    };
    const start = async () => {
      try {
        const code = takeCode();
        if (code && !(await redeem(code))) {
          // The listener refused the code and printed the owner a new link.
          setProblem(NO_SESSION);
          halted = true;
        }
      } catch (_) {
        setProblem("ae web is not reachable");
      }
      if (!stored()) {
        setProblem(NO_SESSION);
      }
      ready = true;
      poll();
    };
    // A link opened in this tab after it loaded changes only the fragment, so
    // the page is not reloaded: take the code from it here.
    const open = async () => {
      if (!ready) {
        return;
      }
      const code = takeCode();
      if (!code) {
        return;
      }
      try {
        const redeemed = await redeem(code);
        if (stopped) {
          return;
        }
        if (redeemed) {
          halted = false;
          setProblem("");
          poll();
        } else if (halted) {
          setProblem(NO_SESSION);
        }
      } catch (_) {
        if (!stopped) {
          setProblem("ae web is not reachable");
        }
      }
    };
    const wake = () => {
      if (document.hidden) {
        away = {};
      } else if (ready) {
        keepRead.current(true);
        poll();
      }
    };
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("hashchange", open);
    start();
    return () => {
      stopped = true;
      clearTimeout(timer);
      clearTimeout(expiry);
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("hashchange", open);
    };
  }, []);

  const shown = card && card.slug === active ? card : null;
  let panel = html`<aside class="panel" aria-label="Topics"></aside>`;
  if (desk && !active) {
    panel = html`<${AllPanel} desk=${desk} lists=${lists} open=${openTopic} revisit=${revisitProps} lines=${lines} route=${state.route} />`;
  } else if (shown) {
    panel = html`<${Card}
      key=${shown.slug}
      card=${shown}
      running=${chosenRow.running}
      fresh=${fresh && !problem}
      closeLine=${startClose}
      outcome=${closed && closed.slug === shown.slug ? closed.text : ""}
      lines=${lines}
      route=${state ? state.route : null}
      decide=${desk ? desk.decide : []}
      compose=${(desk && desk.compose) || COMPOSE}
      pinned=${pins.includes(shown.slug)}
      full=${!pins.includes(shown.slug) && pins.length >= PINS_MAX}
      pin=${pinTab}
    />`;
  } else if (active) {
    // While the card loads, the desk's row already names the topic and its group.
    const group = desk ? desk.groups.find((one) => one.rows.some((row) => row.slug === active)) : null;
    const row = group ? group.rows.find((one) => one.slug === active) : null;
    panel = row
      ? html`<aside class="panel pend" aria-label="Topic">
          <div class="hd"><h2>${row.title || row.slug}</h2></div>
          <p class="sub">#${row.slug} · ${GROUPS[group.group] || group.group}</p>
        </aside>`
      : html`<aside class="panel" aria-label="Topic"><p class="note">Reading #${active}.</p></aside>`;
  }
  return html`<div class=${"app view-" + view}>
    ${problem ? html`<p class="problem" role="status">${problem}</p>` : null}
    ${cardProblem && (cardProblem.lost || !problem)
      ? html`<p class="problem" role="status">${cardProblem.text}</p>`
      : null}
    <main>
      <div class="left">
        <${SidePanel}
          lists=${lists}
          unread=${counts}
          active=${active}
          select=${selectTab}
          dead=${dead}
          owed=${owed}
          untagged=${untagged}
          since=${Math.min(...loose.map((row) => row.since))}
          overview=${() => openTopic("")}
        />
        <${Standing} state=${state} signedOut=${signedOut} />
      </div>
      <${Handle} column=${LEFT} />
      <section class="chat" aria-label="Chat">
        ${current && !active && !walk
          ? html`<${Strip} entry=${current} count=${quiet.length} next=${nextRevisit} open=${openTopic} />`
          : null}
        ${state
          ? html`<${Stream}
              key=${"s" + active}
              chat=${state.chat}
              absent=${state.orchestrator?.state === "absent"}
              tag=${active}
              first=${first}
              book=${book.current}
              keepRead=${keepRead}
              turns=${(shown && shown.turns) || null}
              report=${setNews}
            />`
          : html`<div class="stream"></div>`}
        <${Composer}
          route=${state ? state.route : null}
          slug=${active}
          desk=${desk}
          news=${news}
          steer=${state ? state.chat.steer : null}
          tick=${tick}
          signedOut=${signedOut}
        />
      </section>
      <${Handle} column=${RIGHT} />
      ${panel}
    </main>
    <nav class="views" aria-label="Views">
      <button
        type="button"
        data-role="view-topics"
        class=${view === "topics" ? "on" : ""}
        onClick=${() => setView("topics")}
      >
        Topics${badge()}
      </button>
      <button type="button" data-role="view-chat" class=${view === "chat" ? "on" : ""} onClick=${() => setView("chat")}>
        Chat
      </button>
      <button type="button" data-role="view-panel" class=${view === "panel" ? "on" : ""} onClick=${() => setView("panel")}>
        ${active ? "Topic" : "Overview"}${active ? null : badge()}
      </button>
    </nav>
    ${walk
      ? html`<${Walk} walk=${walk} route=${state ? state.route : null} state=${state} stop=${stopWalk} />`
      : null}
  </div>`;
}

render(html`<${App} />`, document.getElementById("root"));

/* Tape review. Index: paste box. View: YouTube player with notes that follow it.
 *
 * The player is a plain youtube-nocookie embed driven with the iframe postMessage
 * protocol, so no YouTube script ever runs in this page (CSP: script-src stays the
 * app's own). We send {"event":"listening"} until the player answers, read
 * currentTime and playerState from its infoDelivery messages, and send
 * {"event":"command","func":...} for seekTo, playVideo and pauseVideo. Messages are
 * only accepted from the embed's origin and its own window. */
var TapePlayer = (function () {
  'use strict';
  var ORIGIN = 'https://www.youtube-nocookie.com';
  var PLAYING = 1;

  return {
    ORIGIN: ORIGIN,

    /* Embed URL for video `id`, answering to the page at `origin`. */
    embedUrl: function (id, origin) {
      return ORIGIN + '/embed/' + encodeURIComponent(id) +
        '?enablejsapi=1&rel=0&playsinline=1&origin=' + encodeURIComponent(origin);
    },

    listening: function () {
      return JSON.stringify({ event: 'listening', id: 1, channel: 'widget' });
    },

    command: function (func, args) {
      return JSON.stringify({ event: 'command', func: func, args: args || [], id: 1, channel: 'widget' });
    },

    /* The message's data if it came from the player (origin and, when given, the
     * frame's window), else null. */
    parse: function (e, frameWindow) {
      if (!e || e.origin !== ORIGIN) return null;
      if (frameWindow && e.source !== frameWindow) return null;
      var d = e.data;
      if (typeof d === 'string') {
        try { d = JSON.parse(d); } catch (_) { return null; }
      }
      if (!d || typeof d !== 'object' || typeof d.event !== 'string') return null;
      return d;
    },

    /* Folds a parsed message into st = { ready, playing, time, at }. `at` is the
     * clock (ms) when `time` was read, for interpolating while playing. */
    apply: function (st, d, clock) {
      var info = d.info;
      if (d.event === 'onReady' || d.event === 'initialDelivery') st.ready = true;
      if ((d.event === 'infoDelivery' || d.event === 'initialDelivery') && info && typeof info === 'object') {
        st.ready = true;
        if (typeof info.currentTime === 'number' && isFinite(info.currentTime)) {
          st.time = Math.max(0, info.currentTime);
          st.at = clock;
        }
        if (typeof info.playerState === 'number') st.playing = info.playerState === PLAYING;
      }
      if (d.event === 'onStateChange' && typeof info === 'number') st.playing = info === PLAYING;
      return st;
    },

    /* Best current time: the last reported one, moved on by the clock while playing. */
    timeAt: function (st, clock) {
      var t = st.time || 0;
      if (st.playing && st.at != null) t += Math.max(0, clock - st.at) / 1000;
      return t;
    }
  };
})();
if (typeof module === 'object' && module.exports) { module.exports = TapePlayer; }

(function () {
  'use strict';
  if (typeof document === 'undefined') return;

  function fmt(s) {
    s = Math.max(0, Math.floor(s));
    var r = s % 60;
    return Math.floor(s / 60) + ':' + (r < 10 ? '0' : '') + r;
  }

  /* ---- index ---- */
  var form = document.getElementById('tape-form');
  if (form) {
    var err = document.getElementById('tape-error');
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      err.textContent = '';
      var body = { url: form.elements.url.value };
      var title = form.elements.title.value.trim();
      if (title) body.title = title;
      CIA.api('POST', '/api/tape', body).then(function (t) {
        window.location.href = CIA.url('/tape/' + t.id);
      }).catch(function (x) { err.textContent = x.message; });
    });
    return;
  }

  /* ---- view ---- */
  var root = document.getElementById('tape');
  if (!root) return;
  var tapeId = root.dataset.tape;
  var list = document.getElementById('notes');
  var empty = document.getElementById('notes-empty');
  var input = document.getElementById('note-text');
  var label = document.getElementById('note-label');
  var nerr = document.getElementById('note-error');
  var noteForm = document.getElementById('note-form');
  var pending = null;
  var activeEl = null;
  var timer = null;

  /* ---- player (postMessage, see TapePlayer above) ---- */
  var frame = CIA.ui(document.createElement('iframe'), 'tape-video', 'unique');
  frame.id = 'player';
  frame.title = 'YouTube video';
  frame.allow = 'autoplay; encrypted-media; picture-in-picture; fullscreen';
  frame.setAttribute('allowfullscreen', '');
  // The page's Referrer-Policy is same-origin; YouTube refuses embeds with no referrer.
  frame.referrerPolicy = 'strict-origin';
  frame.src = TapePlayer.embedUrl(root.dataset.video, window.location.origin);
  document.getElementById('player').replaceWith(frame);

  var yt = { ready: false, playing: false, time: 0, at: null };
  var heard = false;
  function send(msg) {
    if (frame.contentWindow) frame.contentWindow.postMessage(msg, TapePlayer.ORIGIN);
  }
  function command(func, args) { send(TapePlayer.command(func, args)); }
  var hello = null;
  frame.addEventListener('load', function () {
    // Say "listening" until the player answers (it may not be ready at load).
    if (hello) window.clearInterval(hello);
    var tries = 0;
    send(TapePlayer.listening());
    hello = window.setInterval(function () {
      if (heard || ++tries > 40) { window.clearInterval(hello); hello = null; return; }
      send(TapePlayer.listening());
    }, 250);
  });
  window.addEventListener('message', function (e) {
    var d = TapePlayer.parse(e, frame.contentWindow);
    if (!d) return;
    if (!heard) {
      heard = true;
      command('addEventListener', ['onStateChange']);
    }
    var was = yt.playing;
    TapePlayer.apply(yt, d, Date.now());
    if (yt.playing && !was) startPoll();
    else if (!yt.playing && was) stopPoll();
  });

  var player = {
    seekTo: function (s) { yt.time = s; yt.at = Date.now(); command('seekTo', [s, true]); },
    playVideo: function () { command('playVideo'); },
    pauseVideo: function () { command('pauseVideo'); }
  };

  function items() { return Array.prototype.slice.call(list.querySelectorAll('.tnote')); }
  function now() { return TapePlayer.timeAt(yt, Date.now()); }

  function sortList() {
    items().sort(function (a, b) {
      return (a.dataset.s - b.dataset.s) || (a.dataset.id - b.dataset.id);
    }).forEach(function (li) { list.appendChild(li); });
    empty.hidden = list.children.length > 0;
  }

  function buildNote(n) {
    var li = CIA.ui(document.createElement('li'), 'tape-note', 'unique');
    li.className = 'tnote';
    li.setAttribute('data-row', '');
    li.dataset.id = n.id;
    li.dataset.s = n.seconds;
    var main = CIA.ui(document.createElement('button'), 'tape-note-main', 'unique');
    main.type = 'button';
    main.className = 'tn-main';
    main.setAttribute('data-reveal', '');
    main.setAttribute('aria-expanded', 'false');
    var t = CIA.ui(document.createElement('b'), 'tape-note-time', 'unique');
    t.className = 'tn-time';
    t.textContent = fmt(n.seconds);
    var x = CIA.ui(document.createElement('span'), 'tape-note-text', 'unique');
    x.className = 'tn-text';
    x.textContent = n.text;
    main.append(t, ' ', x);
    var act = CIA.ui(document.createElement('span'), 'tape-note-actions', 'unique');
    act.className = 'tn-actions';
    ['edit', 'delete'].forEach(function (a) {
      var b = CIA.ui(document.createElement('button'), 'button', 'shared', 'small');
      b.type = 'button';
      b.className = 'btn sm';
      b.dataset.act = a;
      b.textContent = a === 'edit' ? 'Edit' : 'Delete';
      act.append(b, ' ');
    });
    li.append(main, act);
    return li;
  }

  function highlight() {
    var t = now(), cur = null;
    items().forEach(function (li) { if (Number(li.dataset.s) <= t) cur = li; });
    if (cur === activeEl) return;
    if (activeEl) { activeEl.classList.remove('now'); CIA.state(activeEl, 'current', false); }
    activeEl = cur;
    if (cur) {
      cur.classList.add('now');
      CIA.state(cur, 'current', true);
      cur.scrollIntoView({ block: 'nearest' });
    }
  }

  function startPoll() {
    if (!timer) timer = window.setInterval(highlight, 300);
  }
  function stopPoll() {
    if (timer) { window.clearInterval(timer); timer = null; }
    highlight();
  }

  function stamp() {
    pending = Math.floor(now());
    player.pauseVideo();
    label.textContent = 'Note at ' + fmt(pending);
    input.focus();
  }

  function resetBox() {
    pending = null;
    input.value = '';
    label.textContent = 'Note';
  }

  document.addEventListener('keydown', function (e) {
    if (e.key !== 'n' && e.key !== 'N') return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    var t = e.target;
    if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
    e.preventDefault();
    stamp();
  });

  input.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') { resetBox(); input.blur(); }
  });

  noteForm.addEventListener('submit', function (e) {
    e.preventDefault();
    var text = input.value.trim();
    if (!text) return;
    var at = pending === null ? Math.floor(now()) : pending;
    nerr.textContent = '';
    CIA.api('POST', '/api/tape/' + tapeId + '/notes', { seconds: at, text: text }).then(function (n) {
      list.appendChild(buildNote(n));
      sortList();
      resetBox();
      input.blur();
      player.playVideo();
    }).catch(function (x) { nerr.textContent = x.message; });
  });

  function edit(li) {
    var textEl = li.querySelector('.tn-text');
    var box = CIA.ui(document.createElement('input'), 'field', 'shared');
    box.className = 'field';
    box.type = 'text';
    box.maxLength = 1000;
    box.value = textEl.textContent;
    box.setAttribute('aria-label', 'Edit note');
    li.appendChild(box);
    box.focus();
    function done(save) {
      var v = box.value.trim();
      box.remove();
      if (!save || !v || v === textEl.textContent) return;
      CIA.api('PATCH', '/api/tape/' + tapeId + '/notes/' + li.dataset.id, { text: v })
        .then(function (n) { textEl.textContent = n.text; })
        .catch(function (x) { nerr.textContent = x.message; });
    }
    box.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); done(true); }
      else if (e.key === 'Escape') done(false);
    });
  }

  list.addEventListener('click', function (e) {
    var li = e.target.closest('.tnote');
    if (!li) return;
    var act = e.target.closest('[data-act]');
    if (act) {
      if (act.dataset.act === 'edit') edit(li);
      else {
        CIA.confirmRow(act, 'Delete this note?', 'Delete', function () {
          CIA.api('DELETE', '/api/tape/' + tapeId + '/notes/' + li.dataset.id).then(function () {
            if (li === activeEl) activeEl = null;
            li.remove();
            empty.hidden = list.children.length > 0;
          }).catch(function (x) { nerr.textContent = x.message; });
        });
      }
      return;
    }
    if (e.target.closest('.tn-main')) {
      player.seekTo(Number(li.dataset.s));
      player.playVideo();
    }
  });

  var tdel = document.getElementById('tape-delete');
  tdel.addEventListener('click', function () {
    CIA.confirmRow(tdel, 'Delete this tape and its notes?', 'Delete tape', function () {
      CIA.api('DELETE', '/api/tape/' + tapeId).then(function () {
        window.location.href = CIA.url('/tape');
      }).catch(function (x) { nerr.textContent = x.message; });
    });
  });
})();

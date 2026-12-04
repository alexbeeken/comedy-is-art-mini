/* Memorizer: pyramid line learning, text and spoken modes. */
(function () {
  var root = document.getElementById('mem-root');
  if (!root) { return; }
  var $ = function (id) { return document.getElementById(id); };
  function el(tag, cls, text) { var e = document.createElement(tag); if (cls) { e.className = cls; } if (text) { e.textContent = text; } return e; }
  var ui = CIA.ui;
  function step(i) {
    var s = (i < m.tgt ? 'learned' : i === m.tgt ? 'current' : '') + (i === m.chunk ? ' chunk' : '');
    var e = ui(el('i', (i < m.tgt ? 'got' : i === m.tgt ? 'cur' : '') + (i === m.chunk ? ' chunk' : '')), 'memorizer-step', 'unique');
    if (s.trim()) { e.setAttribute('data-state', s.trim()); }
    return e;
  }

  var linesUrl = root.dataset.lines, progressUrl = root.dataset.progress, storeKey = root.dataset.store;
  var ML = [], ME = '', mine = [], saved = {};
  var m = { tgt: 0, chunk: 0, pos: 0, phase: 'none', isNew: true, typed: '', spoken: false, playing: false, auto: true };
  var mT = null, mTok = 0, mInit = true;

  /* Where a run or "Practice again" starts for my line i: the line before it when that is
     someone else's (my cue), else my line itself. In a bit every line is mine, so a run
     starts at the line and the line before only shows as context. */
  function mCue(i) { return i > 0 && ML[i - 1].part !== ME ? i - 1 : i; }
  function mStop() { clearTimeout(mT); mTok++; if (window.speechSynthesis) { try { window.speechSynthesis.cancel(); } catch (e) {} } }
  function showError(msg) { var e = $('mem-error'); e.textContent = msg || ''; e.hidden = !msg; }

  /* progress: owner -> server, cast guest -> localStorage only (never a server write) */
  function readLocal() { try { return JSON.parse(localStorage.getItem(storeKey) || '{}') || {}; } catch (e) { return {}; } }
  function save() {
    if (!ME) { return; }
    saved[ME] = { target: m.tgt, chunk: m.chunk };
    if (progressUrl) {
      CIA.api('PUT', progressUrl, { part: ME, target: m.tgt, chunk: m.chunk })
        .then(function () { showError(''); })
        .catch(function (e) { showError('Progress was not saved: ' + e.message); });
    } else {
      try { var all = readLocal(); all[ME] = saved[ME]; localStorage.setItem(storeKey, JSON.stringify(all)); } catch (e) {}
    }
  }

  function mEnter() {
    mStop();
    var isMine = ML[m.pos].part === ME;
    if (m.spoken) { m.phase = isMine ? 'say' : 'other'; }
    else { m.phase = !isMine ? 'other' : (m.pos === mine[m.tgt] && m.isNew ? 'preview' : 'type'); }
    m.typed = '';
    mPaint();
    if (m.spoken && m.playing) { mRun(); }
  }
  function mPass() { m.pos = mCue(mine[m.chunk]); mEnter(); }
  function mNext() {
    if (m.pos === mine[m.tgt]) { mStop(); m.phase = 'judge'; mPaint(); }
    else { m.pos++; mEnter(); }
  }
  function mRun() {
    if (m.phase !== 'other' && m.phase !== 'say') { return; }
    var tok = ++mTok, text = ML[m.pos].text;
    function go() { if (tok === mTok) { mNext(); } }
    if (m.phase === 'other') {
      if (window.speechSynthesis && window.SpeechSynthesisUtterance) {
        try {
          var u = new SpeechSynthesisUtterance(text);
          u.onend = function () { if (tok === mTok) { clearTimeout(mT); mNext(); } };
          window.speechSynthesis.speak(u);
        } catch (e) {}
      }
      mT = setTimeout(go, 1500 + text.length * 90);
    } else if (m.auto) {
      var ms = 2000 + text.length * 70, bar = $('mem-bar');
      if (bar) {
        bar.style.transition = 'none'; bar.style.width = '100%';
        requestAnimationFrame(function () { requestAnimationFrame(function () { bar.style.transition = 'width ' + ms + 'ms linear'; bar.style.width = '0%'; }); });
      }
      mT = setTimeout(go, ms);
    }
  }
  function mBtn(label, fn, primary) { var b = ui(el('button', 'btn' + (primary ? ' primary' : ''), label), 'button', 'shared', primary ? 'primary' : ''); b.type = 'button'; b.addEventListener('click', function () { fn(); }); return b; }

  function mPaint() {
    var st = $('mem-stage'), pyr = $('mem-pyr'), kids = [], focus = null, done = m.phase === 'done';
    pyr.replaceChildren.apply(pyr, mine.map(function (_, i) { return step(i); }));
    $('mem-play').textContent = m.playing ? 'Pause' : 'Play';
    if (m.phase === 'none') {
      $('mem-status').textContent = '';
      var msg = !ML.length ? 'This script has no spoken lines.'
        : !ME ? 'Pick your part in the menu above to start.'
        : ME + ' has no lines in this script.';
      st.replaceChildren(ui(el('p', 'mline', msg), 'memorizer-line', 'unique'));
      return;
    }
    $('mem-status').textContent = done ? 'You have all ' + mine.length + ' of your lines.' : 'Learning your line ' + (m.tgt + 1) + ' of ' + mine.length + '. Restarts go back to your line ' + (m.chunk + 1) + '.';
    if (done) {
      focus = mBtn('Start over', function () { m.tgt = 0; m.chunk = 0; m.isNew = true; save(); mPass(); }, true);
      kids.push(ui(el('p', 'mline', 'That is the whole sketch.'), 'memorizer-line', 'unique'), focus);
    } else {
      var line = ML[m.pos], isMine = line.part === ME, ctl = ui(el('div', 'ctl'), 'layout', 'shared');
      if (isMine && m.pos > 0) { kids.push(ui(el('p', 'mcue', ML[m.pos - 1].part + ': ' + ML[m.pos - 1].text), 'memorizer-cue', 'unique')); }
      kids.push(ui(el('span', 'mwho', line.part + (isMine ? ' (you)' : '')), 'memorizer-speaker', 'unique', isMine ? 'mine' : ''));
      if (m.phase === 'other') {
        kids.push(ui(el('p', 'mline', line.text), 'memorizer-line', 'unique'));
        if (m.spoken) { kids.push(ui(el('p', 'meta', m.playing ? 'Reading aloud…' : 'Press Play to hear this line.'), 'meta', 'shared')); }
        else { focus = mBtn('Next line', mNext, true); ctl.append(focus); }
      } else if (m.phase === 'preview') {
        kids.push(ui(el('span', 'tag obs', 'New line'), 'tag', 'shared', 'new'), ui(el('p', 'mline', line.text), 'memorizer-line', 'unique'));
        focus = mBtn('Hide it and try', function () { m.isNew = false; m.phase = 'type'; mPaint(); }, true); ctl.append(focus);
      } else if (m.phase === 'type') {
        var inp = ui(el('input', 'field'), 'field', 'shared'), emsg = ui(el('p', 'meta'), 'form-error', 'shared');
        inp.id = 'mem-input'; inp.maxLength = 500; inp.placeholder = 'Type the line from memory'; inp.setAttribute('aria-label', 'Your line, from memory');
        var submit = function () {
          var v = inp.value.trim();
          if (!v) { emsg.textContent = 'Type something first, even a rough version.'; inp.focus({ preventScroll: true }); return; }
          m.typed = v; m.phase = m.pos === mine[m.tgt] ? 'judge' : 'reveal'; mPaint();
        };
        inp.addEventListener('keydown', function (e) { if (e.key === 'Enter') { e.preventDefault(); submit(); } });
        kids.push(inp, emsg); ctl.append(mBtn('Show the line', submit, true)); focus = inp;
      } else if (m.phase === 'say') {
        kids.push(ui(el('p', 'mline', line.text), 'memorizer-line', 'unique'));
        if (m.auto) { var bar = ui(el('div', 'mbar'), 'progress-track', 'shared', 'countdown'), fill = ui(el('i'), 'progress-fill', 'shared'); fill.id = 'mem-bar'; bar.append(fill); kids.push(bar); }
        focus = mBtn('Next line', mNext, !m.auto); ctl.append(focus);
      } else {
        if (m.typed) { kids.push(ui(el('p', 'mtyped', 'You typed: ' + m.typed), 'memorizer-typed', 'unique')); }
        kids.push(ui(el('p', 'mline', line.text), 'memorizer-line', 'unique'));
        if (m.phase === 'reveal') { focus = mBtn('Next line', mNext, true); ctl.append(focus); }
        else {
          focus = mBtn('Have it', function () {
            m.tgt++;
            save();
            if (m.tgt >= mine.length) { mStop(); m.phase = 'done'; mPaint(); } else { m.isNew = true; mPass(); }
          }, true);
          ctl.append(focus,
            mBtn('Practice again', function () { m.pos = mCue(mine[m.tgt]); mEnter(); }),
            mBtn('Don’t have it', function () { mPass(); }));
        }
      }
      kids.push(ctl);
    }
    st.replaceChildren.apply(st, kids);
    if (!mInit && focus) { focus.focus({ preventScroll: true }); }
  }

  function active() { return m.phase !== 'none'; }
  function mMode(sp) {
    m.spoken = sp; m.playing = false; mStop();
    $('mem-text').setAttribute('aria-pressed', String(!sp));
    $('mem-spoken').setAttribute('aria-pressed', String(sp));
    $('mem-spk').hidden = !sp;
    if (m.phase === 'none' || m.phase === 'done') { mPaint(); } else { mPass(); }
  }
  $('mem-text').addEventListener('click', function () { mMode(false); });
  $('mem-spoken').addEventListener('click', function () { mMode(true); });
  $('mem-play').addEventListener('click', function () {
    if (!active()) { return; }
    m.playing = !m.playing;
    if (m.playing) { mPaint(); mRun(); } else { mStop(); mPaint(); }
  });
  $('mem-auto').addEventListener('change', function () { m.auto = $('mem-auto').checked; if (active() && m.phase !== 'done' && m.phase !== 'judge') { mEnter(); } });
  $('mem-chunk').addEventListener('click', function () { if (active() && m.phase !== 'done') { m.chunk = m.tgt; save(); mPass(); } });
  $('mem-top').addEventListener('click', function () { if (active() && m.phase !== 'done') { m.chunk = 0; save(); mPass(); } });

  /* choose a part and resume its saved progress */
  function choose(part) {
    mStop();
    ME = part; mine = []; m.playing = false; m.isNew = true; m.tgt = 0; m.chunk = 0;
    ML.forEach(function (l, i) { if (l.part === ME) { mine.push(i); } });
    if (!ME || !mine.length) { m.phase = 'none'; mPaint(); return; }
    var p = saved[ME];
    if (p && Number.isInteger(p.target) && Number.isInteger(p.chunk)) {
      m.tgt = Math.max(0, Math.min(p.target, mine.length));
      m.chunk = Math.max(0, Math.min(p.chunk, m.tgt, mine.length - 1));
    }
    if (m.tgt >= mine.length) { m.phase = 'done'; mPaint(); return; }
    mPass();
  }

  /* A bit has no part menu: its one part (ME) comes from the page. */
  var meSel = $('mem-me');
  if (meSel) {
    meSel.addEventListener('change', function () {
      showError('');
      choose(meSel.value);
      if (!progressUrl) { try { localStorage.setItem(storeKey + ':part', ME); } catch (e) {} }
    });
  }

  CIA.api('GET', linesUrl).then(function (d) {
    ML = d.lines || [];
    saved = progressUrl ? (d.progress || {}) : readLocal();
    var want = root.dataset.part;
    if (!meSel) { choose(want); mInit = false; return; }
    if (!want && !progressUrl) {
      /* no default part from the server: use the part last chosen on this device */
      try { var last = localStorage.getItem(storeKey + ':part'); if (last && (d.parts || []).indexOf(last) >= 0) { want = last; } } catch (e) {}
    }
    meSel.value = want || '';
    choose(meSel.value);
    mInit = false;
  }).catch(function (e) { showError('Could not load the lines: ' + e.message); });
})();

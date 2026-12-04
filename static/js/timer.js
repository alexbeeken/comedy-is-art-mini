/* Writing timer widget (SPEC section 7, timer). Lives in #timer-slot on every page.
 * The page carries the first state in data-timer (the same JSON GET /api/timer returns, so
 * no request on load); later syncs (panel open, tab visible, heartbeat) use the API. The
 * clock ticks locally from server timestamps. Without data-timer it fetches once. */
(function () {
  'use strict';
  var slot = document.getElementById('timer-slot');
  if (!slot || !window.CIA) { return; }
  var ui = CIA.ui;

  var NAMES = { standup: 'Stand-up', sketch: 'Sketch', improv: 'Improv', none: 'No focus' };
  var KEYS = ['standup', 'sketch', 'improv', 'none'];
  var SOUND_KEY = 'cia_timer_sound';
  var baseTitle = document.title;

  var st = { closed: 0, running: null, offset: 0, goal: (parseInt(slot.dataset.goal, 10) || 30) * 60, sessions: [], today: '' };
  var sel = KEYS.indexOf(slot.dataset.mode) >= 0 ? slot.dataset.mode : 'none';
  var beeped = false, loaded = false, tickId = null, beatId = null, opener = null;

  function pad(n) { return (n < 10 ? '0' : '') + n; }
  function fmt(s) { s = Math.max(0, Math.floor(s)); return pad(Math.floor(s / 60)) + ':' + pad(s % 60); }
  function hhmm(ms) { var d = new Date(ms); return pad(d.getHours()) + ':' + pad(d.getMinutes()); }
  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) { e.className = cls; }
    if (text !== undefined) { e.textContent = text; }
    return e;
  }
  function soundOn() { try { return localStorage.getItem(SOUND_KEY) === '1'; } catch (e) { return false; } }
  function setSound(on) { try { localStorage.setItem(SOUND_KEY, on ? '1' : '0'); } catch (e) { /* ignore */ } }
  function serverNow() { return Date.now() + st.offset; }
  function runningSecs() { return st.running ? Math.max(0, (serverNow() - st.running.start) / 1000) : 0; }
  function total() { return st.closed + runningSecs(); }

  /* ------------------------------------------------------------ DOM */

  var btn = ui(el('button', 'tbtn'), 'timer-button', 'unique');
  btn.type = 'button';
  btn.setAttribute('aria-haspopup', 'dialog');
  btn.setAttribute('aria-expanded', 'false');
  var mini = ui(el('b'), 'timer-readout', 'unique'), miniGoal = ui(el('span'), 'timer-goal', 'unique');
  mini.append(ui(el('span', 'mt', '00:00'), 'timer-time', 'unique'), ' ', miniGoal);
  var miniTrack = ui(el('div', 'track'), 'progress-track', 'shared'), miniFill = ui(el('i'), 'progress-fill', 'shared');
  miniTrack.append(miniFill);
  var counts = ui(el('span', 'tcounts'), 'timer-counts', 'unique');
  btn.append(mini, miniTrack, counts);
  /* phones: the time in the top bar opens the panel too (templates/base.html) */
  var peek = document.getElementById('timer-peek');
  if (peek) { peek.hidden = false; }

  var panel = ui(el('div', 'tpanel'), 'timer-panel', 'unique');
  panel.id = 'timer-panel';
  panel.hidden = true;
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Writing timer');
  btn.setAttribute('aria-controls', panel.id);

  var tpop = ui(el('div', 'tpop'), 'timer-controls', 'unique');
  var head = ui(el('div', 'thead'), 'timer-head', 'unique');
  var label = ui(el('span', 'label', 'Today'), 'label', 'shared');
  var close = ui(el('button', 'btn tclose', 'Close'), 'button', 'shared', 'small');
  close.type = 'button';
  head.append(label, close);
  var clock = ui(el('div', 'clock'), 'timer-clock', 'unique'), clockNum = ui(el('span', 'cn', '00:00'), 'timer-time', 'unique'), clockGoal = ui(el('span'), 'timer-goal', 'unique');
  clock.append(clockNum, ' ', clockGoal);
  var track = ui(el('div', 'track'), 'progress-track', 'shared'), fill = ui(el('i'), 'progress-fill', 'shared');
  track.append(fill);
  var focusBox = ui(el('div', 'focus'), 'focus-picker', 'unique');
  focusBox.setAttribute('role', 'group');
  focusBox.setAttribute('aria-label', 'Session focus');
  KEYS.forEach(function (k) {
    var b = ui(el('button'), 'focus-option', 'unique', k);
    b.type = 'button';
    b.dataset.f = k;
    b.append(ui(el('i', 'dot ' + k), 'focus-dot', 'shared', k), NAMES[k]);
    focusBox.append(b);
  });
  var go = ui(el('button', 'btn primary', 'Start'), 'button', 'shared', 'primary');
  go.type = 'button';
  var state = ui(el('span', 'meta', 'Stopped'), 'meta', 'shared');
  state.setAttribute('role', 'status');
  var err = ui(el('span', 'meta terr'), 'form-error', 'shared');
  err.setAttribute('role', 'alert');
  var soundLabel = ui(el('label', 'tsound'), 'checkbox-label', 'shared'), sound = ui(el('input'), 'checkbox', 'shared');
  sound.type = 'checkbox';
  sound.checked = soundOn();
  soundLabel.append(sound, ' Sound at goal');
  tpop.append(head, clock, track, focusBox, ui(el('div', 'ctl'), 'layout', 'shared'), state, err, soundLabel);
  tpop.querySelector('.ctl').append(go);

  var tlog = ui(el('div', 'tlog'), 'timer-log', 'unique');
  tlog.append(ui(el('h4', '', 'Today’s sessions'), 'timer-log-heading', 'unique'));
  var sess = ui(el('div', 'sess'), 'session-list', 'shared');
  tlog.append(sess);
  panel.append(tpop, tlog);
  slot.append(btn, panel);

  /* ------------------------------------------------------------ paint */

  function beep() {
    try {
      var Ctx = window.AudioContext || window.webkitAudioContext;
      if (!Ctx) { return; }
      var ctx = new Ctx(), osc = ctx.createOscillator(), gain = ctx.createGain();
      osc.frequency.value = 880;
      gain.gain.value = 0.15;
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start();
      osc.stop(ctx.currentTime + 0.35);
      osc.onended = function () { ctx.close(); };
    } catch (e) { /* audio unavailable */ }
  }

  function paintSessions() {
    sess.textContent = '';
    if (!st.sessions.length) { sess.append(ui(el('span', 'meta', 'Nothing yet today.'), 'empty-state', 'shared')); return; }
    st.sessions.forEach(function (s) {
      var row = ui(el('div'), 'session-row', 'shared'), f = ui(el('span', 'f'), 'session-focus', 'shared');
      if (!s.ended_at) { CIA.state(row, 'running', true); }
      f.append(ui(el('i', 'dot ' + s.focus), 'focus-dot', 'shared', s.focus), NAMES[s.focus] || s.focus);
      var end = s.ended_at ? hhmm(Date.parse(s.ended_at)) : 'now';
      var secs = s.ended_at ? s.seconds : runningSecs();
      row.append(ui(el('span', '', hhmm(Date.parse(s.started_at)) + ' – ' + end), 'session-time', 'shared'), f, ui(el('span', 'sd', fmt(secs)), 'session-length', 'shared'));
      sess.append(row);
    });
    /* the panel lists the latest sessions; the calendar day has every one */
    if (st.total > st.sessions.length && st.today) {
      var all = ui(el('a', 'meta', 'All ' + st.total + ' sessions today'), 'link', 'shared');
      all.href = CIA.url('/calendar?day=' + st.today);
      sess.append(all);
    }
  }

  function paint() {
    var t = total(), reached = t >= st.goal;
    var pct = Math.min(100, st.goal ? t / st.goal * 100 : 0);
    mini.firstChild.textContent = fmt(t);
    miniGoal.textContent = 'of ' + fmt(st.goal);
    clockNum.textContent = fmt(t);
    clockGoal.textContent = 'of ' + fmt(st.goal);
    miniFill.style.width = pct + '%';
    fill.style.width = pct + '%';
    mini.classList.toggle('hit', reached);
    clock.classList.toggle('hit', reached);
    CIA.state(mini, 'goal', reached);
    CIA.state(clock, 'goal', reached);
    CIA.state(slot, 'running', !!st.running);
    var active = st.running ? st.running.focus : sel;
    Array.prototype.forEach.call(focusBox.children, function (b) {
      b.setAttribute('aria-pressed', String(b.dataset.f === active));
    });
    counts.textContent = active === 'none' ? 'No focus' : 'Counts as ' + NAMES[active];
    if (peek) {
      peek.textContent = fmt(t);
      CIA.state(peek, 'goal', reached);
      CIA.state(peek, 'running', !!st.running);
    }
    go.textContent = st.running ? 'Stop' : 'Start';
    state.textContent = st.running
      ? 'Running · ' + NAMES[st.running.focus] + ' since ' + hhmm(st.running.start)
      : 'Stopped';
    document.title = reached ? '✓ ' + baseTitle : baseTitle;
    if (reached && !beeped) {
      beeped = true;
      if (loaded && st.running && soundOn()) { beep(); }
    } else if (!reached) {
      beeped = false;
    }
    if (st.running && !panel.hidden) { paintSessions(); }
    /* other parts of the page (the Home checklist) follow the timer through this */
    document.dispatchEvent(new CustomEvent('cia:timer-state', { detail: { seconds: t, goal: st.goal, running: !!st.running, loaded: loaded } }));
  }

  /* ------------------------------------------------------------ server */

  function apply(d) {
    st.offset = Date.parse(d.now) - Date.now();
    st.goal = d.goal_minutes * 60;
    st.sessions = d.sessions_today;
    st.total = d.sessions_today_total || st.sessions.length;
    if (d.today) { st.today = d.today; }
    st.running = d.running ? { id: d.running.id, focus: d.running.focus, start: Date.parse(d.running.started_at) } : null;
    var elapsed = st.running ? Math.max(0, (Date.parse(d.now) - st.running.start) / 1000) : 0;
    st.closed = d.today_seconds - elapsed;
    if (st.running) { sel = st.running.focus; }
    if (!loaded) { beeped = total() >= st.goal; loaded = true; }
    schedule();
    paint();
    paintSessions();
  }

  function schedule() {
    if (st.running && !tickId) { tickId = setInterval(paint, 1000); }
    if (st.running && !beatId) { beatId = setInterval(heartbeat, 60000); }
    if (!st.running) {
      if (tickId) { clearInterval(tickId); tickId = null; }
      if (beatId) { clearInterval(beatId); beatId = null; }
    }
  }

  function call(method, url, body) {
    err.textContent = '';
    return CIA.api(method, url, body).then(apply).catch(function (e) {
      err.textContent = e.message;
      return sync();
    });
  }
  function sync() { return CIA.api('GET', '/api/timer').then(apply).catch(function () { /* offline: keep ticking */ }); }
  function heartbeat() { CIA.api('POST', '/api/timer/heartbeat').then(apply).catch(function () { /* retry next beat */ }); }

  /* ------------------------------------------------------------ panel */

  function openPanel() {
    if (!panel.hidden) { return; }
    opener = document.activeElement;
    panel.hidden = false;
    btn.setAttribute('aria-expanded', 'true');
    paintSessions();
    go.focus();
    sync();
  }
  function closePanel() {
    if (panel.hidden) { return; }
    panel.hidden = true;
    btn.setAttribute('aria-expanded', 'false');
    (opener && opener.focus ? opener : btn).focus();
  }

  function togglePanel() { if (panel.hidden) { openPanel(); } else { closePanel(); } }
  btn.addEventListener('click', togglePanel);
  if (peek) { peek.addEventListener('click', togglePanel); }
  close.addEventListener('click', closePanel);
  document.addEventListener('keydown', function (e) { if (e.key === 'Escape' && !panel.hidden) { closePanel(); } });
  document.addEventListener('click', function (e) {
    if (!panel.hidden && !slot.contains(e.target) && !(peek && peek.contains(e.target))) { panel.hidden = true; btn.setAttribute('aria-expanded', 'false'); }
  });
  /* deferred so the click that asked for it is not also counted as an outside click */
  document.addEventListener('cia:timer-open', function () { setTimeout(openPanel, 0); });
  document.addEventListener('visibilitychange', function () { if (!document.hidden) { sync(); } });

  function toggle() {
    if (st.running) { return call('POST', '/api/timer/stop'); }
    return call('POST', '/api/timer/start', { focus: sel });
  }
  go.addEventListener('click', toggle);
  /* a button elsewhere (Home's "Start timer") starts or stops it and shows the panel */
  document.addEventListener('cia:timer-toggle', function () {
    setTimeout(openPanel, 0);
    toggle();
  });
  focusBox.addEventListener('click', function (e) {
    var b = e.target.closest('button');
    if (!b) { return; }
    sel = b.dataset.f;
    if (st.running) { call('POST', '/api/timer/focus', { focus: sel }); } else { paint(); }
  });
  sound.addEventListener('change', function () {
    setSound(sound.checked);
    if (sound.checked) { beep(); }
  });

  function dated() {
    var d = new Date();
    label.textContent = 'Today · ' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) + '-' + String(d.getFullYear()).slice(2);
  }
  var first = null;
  try { first = slot.dataset.timer ? JSON.parse(slot.dataset.timer) : null; } catch (e) { first = null; }
  label.textContent = 'Today';
  if (first && first.now && first.sessions_today) {
    apply(first);
    dated();
  } else {
    paint();
    sync().then(dated);
  }
})();

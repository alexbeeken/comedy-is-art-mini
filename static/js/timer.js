/* Writing timer widget (SPEC section 7, timer). Lives in #timer-slot on every page.
 * Server state comes from GET /api/timer; the clock ticks locally from server timestamps. */
(function () {
  'use strict';
  var slot = document.getElementById('timer-slot');
  if (!slot || !window.CIA) { return; }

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

  var btn = el('button', 'tbtn');
  btn.type = 'button';
  btn.setAttribute('aria-haspopup', 'dialog');
  btn.setAttribute('aria-expanded', 'false');
  var mini = el('b'), miniGoal = el('span');
  mini.append(el('span', 'mt', '00:00'), ' ', miniGoal);
  var miniTrack = el('div', 'track'), miniFill = el('i');
  miniTrack.append(miniFill);
  btn.append(mini, miniTrack);

  var panel = el('div', 'tpanel');
  panel.id = 'timer-panel';
  panel.hidden = true;
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Writing timer');
  btn.setAttribute('aria-controls', panel.id);

  var tpop = el('div', 'tpop');
  var head = el('div', 'thead');
  var label = el('span', 'label', 'Today');
  var close = el('button', 'btn tclose', 'Close');
  close.type = 'button';
  head.append(label, close);
  var clock = el('div', 'clock'), clockNum = el('span', 'cn', '00:00'), clockGoal = el('span');
  clock.append(clockNum, ' ', clockGoal);
  var track = el('div', 'track'), fill = el('i');
  track.append(fill);
  var focusBox = el('div', 'focus');
  focusBox.setAttribute('role', 'group');
  focusBox.setAttribute('aria-label', 'Session focus');
  KEYS.forEach(function (k) {
    var b = el('button');
    b.type = 'button';
    b.dataset.f = k;
    b.append(el('i', 'dot ' + k), NAMES[k]);
    focusBox.append(b);
  });
  var go = el('button', 'btn primary', 'Start');
  go.type = 'button';
  var state = el('span', 'meta', 'Stopped');
  state.setAttribute('role', 'status');
  var err = el('span', 'meta terr');
  err.setAttribute('role', 'alert');
  var soundLabel = el('label', 'tsound'), sound = el('input');
  sound.type = 'checkbox';
  sound.checked = soundOn();
  soundLabel.append(sound, ' Sound at goal');
  tpop.append(head, clock, track, focusBox, el('div', 'ctl'), state, err, soundLabel);
  tpop.querySelector('.ctl').append(go);

  var tlog = el('div', 'tlog');
  tlog.append(el('h4', '', 'Today’s sessions'));
  var sess = el('div', 'sess');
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
    if (!st.sessions.length) { sess.append(el('span', 'meta', 'Nothing yet today.')); return; }
    st.sessions.forEach(function (s) {
      var row = el('div'), f = el('span', 'f');
      f.append(el('i', 'dot ' + s.focus), NAMES[s.focus] || s.focus);
      var end = s.ended_at ? hhmm(Date.parse(s.ended_at)) : 'now';
      var secs = s.ended_at ? s.seconds : runningSecs();
      row.append(el('span', '', hhmm(Date.parse(s.started_at)) + ' – ' + end), f, el('span', 'sd', fmt(secs)));
      sess.append(row);
    });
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
    var active = st.running ? st.running.focus : sel;
    Array.prototype.forEach.call(focusBox.children, function (b) {
      b.setAttribute('aria-pressed', String(b.dataset.f === active));
    });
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
  }

  /* ------------------------------------------------------------ server */

  function apply(d) {
    st.offset = Date.parse(d.now) - Date.now();
    st.goal = d.goal_minutes * 60;
    st.sessions = d.sessions_today;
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

  btn.addEventListener('click', function () { if (panel.hidden) { openPanel(); } else { closePanel(); } });
  close.addEventListener('click', closePanel);
  document.addEventListener('keydown', function (e) { if (e.key === 'Escape' && !panel.hidden) { closePanel(); } });
  document.addEventListener('click', function (e) {
    if (!panel.hidden && !slot.contains(e.target)) { panel.hidden = true; btn.setAttribute('aria-expanded', 'false'); }
  });
  /* deferred so the click that asked for it is not also counted as an outside click */
  document.addEventListener('cia:timer-open', function () { setTimeout(openPanel, 0); });
  document.addEventListener('visibilitychange', function () { if (!document.hidden) { sync(); } });

  go.addEventListener('click', function () {
    if (st.running) { call('POST', '/api/timer/stop'); } else { call('POST', '/api/timer/start', { focus: sel }); }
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

  label.textContent = 'Today';
  paint();
  sync().then(function () {
    var d = new Date();
    label.textContent = 'Today · ' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) + '-' + String(d.getFullYear()).slice(2);
  });
})();

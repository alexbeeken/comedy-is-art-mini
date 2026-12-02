/* Home: the "Write for N minutes" task starts and stops the writing timer and follows it live. */
(function () {
  'use strict';
  var b = document.getElementById('home-start-timer');
  if (!b) { return; }
  var task = b.closest('[data-ui="task"]');
  var chk = task && task.querySelector('[data-ui="task-check"]');
  var detail = task && task.querySelector('[data-ui="task-detail"]');
  var fill = task && task.querySelector('[data-ui="progress-fill"]');

  function fmt(s) {
    s = Math.max(0, Math.floor(s));
    var r = s % 60;
    return Math.floor(s / 60) + ':' + (r < 10 ? '0' : '') + r;
  }

  b.addEventListener('click', function () {
    document.dispatchEvent(new CustomEvent('cia:timer-toggle'));
  });

  document.addEventListener('cia:timer-state', function (e) {
    var d = e.detail;
    if (!d || !d.loaded) { return; }
    var done = d.goal > 0 && d.seconds >= d.goal;
    b.textContent = d.running ? 'Stop timer' : 'Start timer';
    b.setAttribute('aria-pressed', String(d.running));
    if (detail) { detail.textContent = 'Any kind of comedy. ' + fmt(d.seconds) + ' so far today.' + (done ? ' Done.' : ''); }
    if (fill) { fill.style.width = Math.min(100, d.goal ? d.seconds / d.goal * 100 : 0) + '%'; }
    if (chk) { chk.classList.toggle('done', done); }
    [task, chk].forEach(function (n) {
      if (!n) { return; }
      if (done) { n.setAttribute('data-state', 'done'); } else { n.removeAttribute('data-state'); }
    });
  });
})();

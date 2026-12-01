/* Questions page and manage page. */
(function () {
  'use strict';
  var $ = function (id) { return document.getElementById(id); };
  function msg(t) { var m = $('q-msg'); if (m) { m.textContent = t; } }

  var TAGS = { observation: ['obs', 'Observation'], idea: ['idea', 'Sketch idea'], log: ['log', 'Logged'] };
  var NOTE = {
    observation: 'Saved to the log and added to the stand-up board as an observation.',
    idea: 'Saved to the log and added to the pitches board as an idea.',
    log: 'Saved to the log.'
  };

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) { e.className = cls; }
    if (text !== undefined) { e.textContent = text; }
    return e;
  }

  function setCount(n) {
    var c = $('q-count');
    if (!c) { return; }
    var t = Number(c.dataset.target);
    c.dataset.n = n;
    c.textContent = n >= t
      ? n + ' answered today. Today’s ' + t + ' are done, and you can keep going.'
      : n + ' of ' + t + ' answered today';
  }

  function setQuestion(q) {
    var h = $('q-text');
    if (q) {
      h.textContent = q.text;
      h.dataset.id = q.id;
    } else {
      h.textContent = 'There are no active questions.';
      delete h.dataset.id;
    }
  }

  /* ---- log entries */
  function paintTag(entry, kind) {
    entry.querySelector('.qs').replaceChildren(el('span', 'tag ' + TAGS[kind][0], TAGS[kind][1]));
  }

  function wireEntry(entry) {
    var ans = entry.querySelector('.ans');
    ans.addEventListener('click', function () {
      ans.setAttribute('aria-expanded', String(entry.classList.toggle('open')));
    });
    entry.querySelectorAll('[data-promote]').forEach(function (b) {
      b.addEventListener('click', function () {
        var to = b.dataset.promote;
        CIA.api('POST', '/api/questions/answers/' + entry.dataset.id + '/promote', { to: to })
          .then(function () { paintTag(entry, to); entry.classList.remove('open'); })
          .catch(function (e) { msg(e.message); });
      });
    });
  }

  function pad(n) { return (n < 10 ? '0' : '') + n; }

  function addEntry(id, question, text, kind) {
    var list = $('q-list'), now = new Date();
    var iso = now.getFullYear() + '-' + pad(now.getMonth() + 1) + '-' + pad(now.getDate());
    var g = list.querySelector('details[data-day="' + iso + '"]');
    if (!g) {
      g = el('details', 'day');
      g.dataset.day = iso;
      var s = el('summary');
      s.append(el('span', '', CIA.fmtDay(iso)), el('span', 'meta'));
      g.append(s, el('div'));
      list.prepend(g);
    }
    var e = el('div', 'qa');
    e.dataset.id = id;
    var b = el('button', 'ans', text);
    b.type = 'button';
    b.setAttribute('aria-expanded', 'false');
    var qs = el('div', 'qs');
    e.append(el('span', 'meta', pad(now.getHours()) + ':' + pad(now.getMinutes())), el('p', 'qq', question), b, qs);
    qs.append(el('span', 'tag ' + TAGS[kind][0], TAGS[kind][1]));
    if (kind === 'log') {
      [['observation', 'Make it an observation'], ['idea', 'Make it a sketch idea']].forEach(function (p) {
        var btn = el('button', 'btn sm', p[1]);
        btn.type = 'button';
        btn.dataset.promote = p[0];
        qs.append(btn);
      });
    }
    var body = g.querySelector(':scope > div');
    body.prepend(e);
    var n = body.children.length;
    g.querySelector('summary .meta').textContent = n + (n === 1 ? ' answer' : ' answers');
    wireEntry(e);
    var empty = $('q-empty');
    if (empty) { empty.remove(); }
  }

  document.querySelectorAll('#q-list .qa').forEach(wireEntry);

  /* ---- answering */
  var answer = $('q-answer');
  function buttons(disabled) {
    document.querySelectorAll('#q-ctl button').forEach(function (x) { x.disabled = disabled; });
  }
  document.querySelectorAll('[data-save]').forEach(function (b) {
    b.addEventListener('click', function () {
      var text = answer.value.trim(), kind = b.dataset.save, h = $('q-text');
      if (!text) { msg('Write an answer first.'); answer.focus(); return; }
      if (!h.dataset.id) { return; }
      var qtext = h.textContent;
      buttons(true);
      CIA.api('POST', '/api/questions/answers', { question_id: Number(h.dataset.id), text: text, save: kind })
        .then(function (r) {
          addEntry(r.id, qtext, text, kind);
          answer.value = '';
          answer.dispatchEvent(new Event('input'));
          setCount(r.answered_today);
          setQuestion(r.question);
          msg(NOTE[kind]);
        })
        .catch(function (e) { msg(e.message); })
        .then(function () { buttons(false); });
    });
  });

  var skip = $('q-skip');
  if (skip) {
    skip.addEventListener('click', function () {
      var h = $('q-text');
      CIA.api('GET', '/api/questions/next?exclude=' + (h.dataset.id || ''))
        .then(function (r) { setQuestion(r.question); msg(''); })
        .catch(function (e) { msg(e.message); });
    });
  }

  /* ---- manage page */
  var add = $('q-add');
  if (add) {
    add.addEventListener('submit', function (ev) {
      ev.preventDefault();
      var text = $('q-new').value.trim();
      if (!text) { msg('Write a question first.'); return; }
      CIA.api('POST', '/api/questions', { text: text })
        .then(function () { window.location.reload(); })
        .catch(function (e) { msg(e.message); });
    });
  }
  document.querySelectorAll('[data-toggle]').forEach(function (b) {
    b.addEventListener('click', function () {
      var row = b.closest('.mrow'), act = b.dataset.toggle;
      CIA.api('POST', '/api/questions/' + row.dataset.id + '/' + act)
        .then(function () {
          var retired = act === 'retire';
          row.classList.toggle('retired', retired);
          row.querySelector('[data-state]').textContent = retired ? 'Retired' : 'Active';
          b.textContent = retired ? 'Restore' : 'Retire';
          b.dataset.toggle = retired ? 'restore' : 'retire';
        })
        .catch(function (e) { msg(e.message); });
    });
  });
})();

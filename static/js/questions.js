/* Questions page and manage page. */
(function () {
  'use strict';
  var $ = function (id) { return document.getElementById(id); };
  var ui = CIA.ui;
  function msg(t) { var m = $('q-msg'); if (m) { m.textContent = t; } }

  var TAGS = { observation: ['obs', 'Observation'], idea: ['idea', 'Sketch idea'], log: ['log', 'Logged'] };
  var NOTE = {
    observation: 'Saved to the log and added to the stand-up board as an observation.',
    idea: 'Saved to the log and added to the sketch board as an idea.',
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
      CIA.state(h, 'empty', false);
    } else {
      h.textContent = 'There are no active questions.';
      delete h.dataset.id;
      CIA.state(h, 'empty', true);
    }
  }

  /* ---- log entries */
  function paintTag(entry, kind) {
    entry.querySelector('.qs').replaceChildren(ui(el('span', 'tag ' + TAGS[kind][0], TAGS[kind][1]), 'tag', 'shared', kind));
  }

  function wireEntry(entry) {
    var ans = entry.querySelector('.ans');
    ans.addEventListener('click', function () {
      var open = entry.classList.toggle('open');
      CIA.state(entry, 'open', open);
      ans.setAttribute('aria-expanded', String(open));
    });
    entry.querySelectorAll('[data-promote]').forEach(function (b) {
      b.addEventListener('click', function () {
        var to = b.dataset.promote;
        CIA.api('POST', '/api/questions/answers/' + entry.dataset.id + '/promote', { to: to })
          .then(function () { paintTag(entry, to); entry.classList.remove('open'); CIA.state(entry, 'open', false); })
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
      g = ui(el('details', 'day'), 'day-group', 'shared');
      g.dataset.day = iso;
      var s = ui(el('summary'), 'day-group-summary', 'shared');
      s.append(ui(el('span', '', CIA.fmtDay(iso)), 'day-group-label', 'shared'), ui(el('span', 'meta'), 'day-group-count', 'shared'));
      g.append(s, ui(el('div'), 'day-group-body', 'shared'));
      list.prepend(g);
    }
    var e = ui(el('div', 'qa'), 'log-entry', 'shared', 'answer');
    e.dataset.id = id;
    var b = ui(el('button', 'ans', text), 'log-entry-text', 'shared');
    b.type = 'button';
    b.setAttribute('aria-expanded', 'false');
    var qs = ui(el('div', 'qs'), 'log-entry-actions', 'shared');
    e.append(ui(el('span', 'meta', pad(now.getHours()) + ':' + pad(now.getMinutes())), 'meta', 'shared'), ui(el('p', 'qq', question), 'question-text', 'unique'), b, qs);
    qs.append(ui(el('span', 'tag ' + TAGS[kind][0], TAGS[kind][1]), 'tag', 'shared', kind));
    if (kind === 'log') {
      [['observation', 'Make it an observation'], ['idea', 'Make it a sketch idea']].forEach(function (p) {
        var btn = ui(el('button', 'btn sm', p[1]), 'button', 'shared', 'small');
        btn.type = 'button';
        btn.dataset.promote = p[0];
        qs.append(btn);
      });
    }
    var body = g.querySelector(':scope > div');
    body.prepend(e);
    /* the count is the day's true total (the body may show only the first page of it) */
    var count = g.querySelector('summary .meta');
    var n = (parseInt(count.textContent, 10) || 0) + 1;
    count.textContent = n + (n === 1 ? ' answer' : ' answers');
    wireEntry(e);
    var empty = $('q-empty');
    if (empty) { empty.remove(); }
  }

  document.querySelectorAll('#q-list .qa').forEach(wireEntry);
  /* answers and day groups that came in through Show more */
  document.addEventListener('cia:more-loaded', function (e) {
    e.detail.added.forEach(function (n) {
      if (n.matches('.qa')) { wireEntry(n); } else { n.querySelectorAll('.qa').forEach(wireEntry); }
    });
  });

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
          /* the question stays: one question can inspire many answers ("Different question" moves on) */
          msg(NOTE[kind]);
          answer.focus();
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

  /* ---- mode dropdown: closes on an outside click or Escape */
  var modes = $('insp-modes');
  if (modes) {
    document.addEventListener('click', function (e) {
      if (modes.open && !modes.contains(e.target)) { modes.open = false; }
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape' && modes.open) { modes.open = false; modes.querySelector('summary').focus(); }
    });
  }

  /* ---- random words */
  var wform = $('w-form');
  if (wform) {
    var wa = $('word-a'), wb = $('word-b'), wtext = $('w-text'), cycle = $('w-cycle');
    var kind = 'observation', added = 0;
    var kbuttons = Array.prototype.slice.call(wform.querySelectorAll('[data-kind]'));
    try { if (localStorage.getItem('cia_standup_kind') === 'joke') { kind = 'joke'; } } catch (e) { /* no storage */ }
    var setKind = function (k) {
      kind = k;
      kbuttons.forEach(function (b) { b.setAttribute('aria-pressed', String(b.dataset.kind === k)); });
      try { localStorage.setItem('cia_standup_kind', k); } catch (e) { /* no storage */ }
    };
    setKind(kind);
    kbuttons.forEach(function (b) { b.addEventListener('click', function () { setKind(b.dataset.kind); wtext.focus(); }); });

    var cycleWords = function () {
      var not = encodeURIComponent(wa.textContent + ',' + wb.textContent);
      CIA.api('GET', '/api/inspiration/words?not=' + not)
        .then(function (r) { wa.textContent = r.words[0]; wb.textContent = r.words[1]; msg(''); })
        .catch(function (e) { msg(e.message); });
    };
    cycle.addEventListener('click', cycleWords);
    document.addEventListener('keydown', function (e) {
      if ((e.key === 'c' || e.key === 'C') && !e.ctrlKey && !e.metaKey && !e.altKey) {
        var t = e.target, tag = t && t.tagName;
        if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (t && t.isContentEditable)) { return; }
        e.preventDefault();
        cycleWords();
      }
    });

    var save = function () {
      var text = wtext.value.trim();
      if (!text) { return; }
      msg('');
      CIA.api('POST', '/api/standup/stickies', { kind: kind, text: text })
        .then(function () {
          added += 1;
          wtext.value = '';
          wtext.dispatchEvent(new Event('input'));
          wtext.focus();
          $('w-count').textContent = added + ' added this visit';
          $('w-added').hidden = false;
        })
        .catch(function (e) { msg(e.message); });
    };
    wform.addEventListener('submit', function (e) { e.preventDefault(); save(); });
    wtext.addEventListener('keydown', function (e) {
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); save(); }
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
  /* delegated: rows also arrive through Show more */
  var manage = $('q-manage');
  if (manage) {
    manage.addEventListener('click', function (e) {
      var b = e.target.closest('[data-toggle]');
      if (!b) { return; }
      var row = b.closest('.mrow'), act = b.dataset.toggle;
      CIA.api('POST', '/api/questions/' + row.dataset.id + '/' + act)
        .then(function () {
          var retired = act === 'retire';
          row.classList.toggle('retired', retired);
          CIA.state(row, 'retired', retired);
          row.querySelector('[data-state-label]').textContent = retired ? 'Retired' : 'Active';
          b.textContent = retired ? 'Restore' : 'Retire';
          b.dataset.toggle = retired ? 'restore' : 'retire';
        })
        .catch(function (err) { msg(err.message); });
    });
  }
})();

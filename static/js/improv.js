/* Improv pages: shuffle decks, a countdown with a beep. Nothing is saved; decks live in memory.
 * Pages are picked by the data-improv attribute on their <section>. No inline code. */
(function () {
  'use strict';

  var deckPromise = null;

  function loadDeck() {
    if (!deckPromise) {
      deckPromise = window.CIA.api('GET', '/api/improv/deck').catch(function (err) {
        deckPromise = null;
        throw err;
      });
    }
    return deckPromise;
  }

  function shuffle(list) {
    for (var i = list.length - 1; i > 0; i--) {
      var j = Math.floor(Math.random() * (i + 1));
      var t = list[i];
      list[i] = list[j];
      list[j] = t;
    }
    return list;
  }

  /* A deck that never repeats a card until every card has been drawn. */
  function Deck(items) {
    this.all = items.slice();
    this.left = [];
    this.last = null;
  }

  Deck.prototype.draw = function () {
    if (!this.all.length) { return null; }
    if (!this.left.length) {
      this.left = shuffle(this.all.slice());
      var n = this.left.length;
      /* the next card drawn is the end of the array: avoid showing the last card again first */
      if (n > 1 && this.left[n - 1] === this.last) {
        var t = this.left[0];
        this.left[0] = this.left[n - 1];
        this.left[n - 1] = t;
      }
    }
    this.last = this.left.pop();
    return this.last;
  };

  function leftText(deck) {
    if (!deck || !deck.last) { return ''; }
    var n = deck.left.length;
    return n ? n + ' left in this round' : 'Last card of this round';
  }

  function pad(n) { return (n < 10 ? '0' : '') + n; }

  function renderCard(card, item, withPlayers) {
    card.classList.remove('error');
    CIA.state(card, 'error', false);
    card.replaceChildren();
    var h = CIA.ui(document.createElement('h2'), 'deck-card-title', 'unique');
    h.textContent = item.name;
    card.appendChild(h);
    if (withPlayers && item.players) {
      var p = CIA.ui(document.createElement('p'), 'meta', 'shared');
      p.className = 'meta';
      p.textContent = 'Players: ' + item.players;
      card.appendChild(p);
    }
    var how = CIA.ui(document.createElement('p'), 'deck-card-text', 'unique');
    how.className = 'how';
    how.textContent = item.how;
    card.appendChild(how);
  }

  function showError(card, message) {
    card.classList.add('error');
    CIA.state(card, 'error', true);
    card.replaceChildren();
    var p = CIA.ui(document.createElement('p'), 'meta', 'shared');
    p.className = 'meta';
    p.textContent = message;
    card.appendChild(p);
  }

  /* ------------------------------------------------------------ games and warm-ups */

  function cardPage(root, key, withPlayers) {
    var card = root.querySelector('[data-card]');
    var button = root.querySelector('[data-shuffle]');
    var left = root.querySelector('[data-left]');
    var deck = null;

    button.addEventListener('click', function () {
      loadDeck().then(function (all) {
        if (!deck) { deck = new Deck(all[key]); }
        var item = deck.draw();
        if (item) { renderCard(card, item, withPlayers); }
        left.textContent = leftText(deck);
      }).catch(function () {
        showError(card, 'Could not load the deck. Try again.');
      });
    });
  }

  /* ------------------------------------------------------------ countdown */

  function countdown(root) {
    var select = root.querySelector('[data-minutes]');
    var start = root.querySelector('[data-start]');
    var reset = root.querySelector('[data-reset]');
    var clock = root.querySelector('[data-clock]');
    var endsAt = 0;
    var tick = null;
    var ctx = null;

    function show(ms) {
      var s = Math.max(0, Math.ceil(ms / 1000));
      clock.textContent = pad(Math.floor(s / 60)) + ':' + pad(s % 60);
    }

    function stopTicking() {
      clearInterval(tick);
      tick = null;
      endsAt = 0;
    }

    function beep() {
      if (!ctx) { return; }
      try {
        var osc = ctx.createOscillator();
        var gain = ctx.createGain();
        osc.type = 'sine';
        osc.frequency.value = 880;
        gain.gain.setValueAtTime(0.3, ctx.currentTime);
        gain.gain.exponentialRampToValueAtTime(0.001, ctx.currentTime + 0.6);
        osc.connect(gain);
        gain.connect(ctx.destination);
        osc.start();
        osc.stop(ctx.currentTime + 0.6);
      } catch (e) {
        /* no audio available: the clock still shows 00:00 */
      }
    }

    start.addEventListener('click', function () {
      var minutes = Number(select.value);
      if (!minutes) { return; }
      /* create the audio context inside the click so browsers allow sound later */
      var AC = window.AudioContext || window.webkitAudioContext;
      if (AC && !ctx) {
        try { ctx = new AC(); } catch (e) { ctx = null; }
      }
      if (ctx && ctx.state === 'suspended') { ctx.resume(); }
      stopTicking();
      clock.classList.remove('done');
      CIA.state(clock, 'done', false);
      endsAt = Date.now() + minutes * 60000;
      show(minutes * 60000);
      reset.disabled = false;
      tick = setInterval(function () {
        var left = endsAt - Date.now();
        if (left > 0) { show(left); return; }
        stopTicking();
        show(0);
        clock.classList.add('done');
        CIA.state(clock, 'done', true);
        beep();
      }, 250);
    });

    reset.addEventListener('click', function () {
      stopTicking();
      clock.classList.remove('done');
      CIA.state(clock, 'done', false);
      clock.textContent = '--:--';
      reset.disabled = true;
    });
  }

  /* ------------------------------------------------------------ suggestions */

  function suggestionsPage(root) {
    var rows = Array.prototype.slice.call(root.querySelectorAll('[data-cat]'));
    var decks = {};

    function drawRow(row, all) {
      var cat = row.dataset.cat;
      if (!decks[cat]) { decks[cat] = new Deck(all.suggestions[cat] || []); }
      var value = row.querySelector('[data-value]');
      var item = decks[cat].draw();
      value.textContent = item === null ? 'Nothing to draw' : item;
      value.classList.toggle('none', item === null);
      CIA.state(value, 'empty', item === null);
    }

    function drawRows(list) {
      loadDeck().then(function (all) {
        list.forEach(function (row) { drawRow(row, all); });
      }).catch(function () {
        list.forEach(function (row) {
          var value = row.querySelector('[data-value]');
          value.textContent = 'Could not load. Try again.';
          value.classList.add('none');
          CIA.state(value, 'empty', true);
        });
      });
    }

    rows.forEach(function (row) {
      row.querySelector('[data-shuffle]').addEventListener('click', function () {
        drawRows([row]);
      });
    });

    root.querySelector('[data-shuffle-all]').addEventListener('click', function () {
      drawRows(rows);
    });
  }

  /* ------------------------------------------------------------ wiring */

  function init() {
    var root = document.querySelector('[data-improv]');
    if (!root || !window.CIA) { return; }
    var kind = root.dataset.improv;
    if (kind === 'games') {
      cardPage(root, 'games', true);
    } else if (kind === 'warmups') {
      cardPage(root, 'warmups', false);
    } else if (kind === 'suggestions') {
      suggestionsPage(root);
    } else {
      return;
    }
    /* start fetching now so the first shuffle is instant; a failure is retried on click */
    loadDeck().catch(function () {});
    if (root.querySelector('[data-start]')) { countdown(root); }
  }

  init();
})();

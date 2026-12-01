/* Portfolio list: "Remove from portfolio" calls the scripts endpoint and drops the row. */
(function () {
  'use strict';
  var list = document.getElementById('portfolio-list');
  if (!list) return;
  var status = document.querySelector('[data-status]');

  function say(text) {
    if (status) status.textContent = text;
  }

  list.addEventListener('click', function (e) {
    var btn = e.target.closest('[data-remove]');
    if (!btn) return;
    var id = btn.dataset.remove;
    btn.disabled = true;
    CIA.api('POST', '/api/scripts/' + id + '/portfolio', { on: false })
      .then(function () {
        var row = btn.closest('[data-id]');
        if (row) row.remove();
        if (!list.children.length) {
          window.location.reload();
          return;
        }
        say('Removed from the portfolio.');
      })
      .catch(function (err) {
        btn.disabled = false;
        say(err.message);
      });
  });
})();

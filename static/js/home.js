(function () {
  var b = document.getElementById('home-start-timer');
  if (b) {
    b.addEventListener('click', function () {
      document.dispatchEvent(new CustomEvent('cia:timer-open'));
    });
  }
})();

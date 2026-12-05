'use strict';


(function () {
  var KEY = 'autofilm-theme';

  var forced = null;
  try {
    forced = new URLSearchParams(window.location.search).get('theme');
  } catch (err) {
    forced = null;
  }

  var theme = forced === 'light' || forced === 'dark' ? forced : null;

  if (!theme) {
    var saved = null;
    try {
      saved = window.localStorage.getItem(KEY);
    } catch (err) {
      saved = null;
    }
    if (saved === 'light' || saved === 'dark') theme = saved;
  }

  if (!theme) {
    theme =
      window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches
        ? 'light'
        : 'dark';
  }

  document.documentElement.dataset.theme = theme;
})();

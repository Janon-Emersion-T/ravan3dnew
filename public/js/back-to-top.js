(() => {
  const button = document.querySelector('.rv-back-top');
  if (!button) return;
  button.addEventListener('click', event => {
    event.preventDefault();
    const behavior = window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth';
    window.scrollTo({top: 0, left: 0, behavior});
    for (const el of [document.scrollingElement, document.documentElement, document.body, ...document.querySelectorAll('main, body > div')]) {
      if (el && el.scrollTop > 0) el.scrollTo({top: 0, behavior});
    }
  });
})();

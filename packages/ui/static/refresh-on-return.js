(() => {
  window.addEventListener("pageshow", (event) => {
    if (event.persisted && document.querySelector("[data-refresh-on-return]")) {
      location.reload();
    }
  });
})();

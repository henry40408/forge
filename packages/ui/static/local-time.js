(() => {
  const pad = (number) => String(number).padStart(2, "0");

  const formatLocal = (date) =>
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;

  const localize = (element) => {
    const date = new Date(element.getAttribute("datetime"));
    if (Number.isNaN(date.getTime())) {
      return;
    }
    if (element.hasAttribute("data-relative")) {
      element.title = formatLocal(date);
      return;
    }
    element.textContent = formatLocal(date);
  };

  document.querySelectorAll("time[datetime]").forEach(localize);
  document.querySelectorAll("input[data-utc-offset]").forEach((input) => {
    input.value = String(-new Date().getTimezoneOffset());
  });
})();

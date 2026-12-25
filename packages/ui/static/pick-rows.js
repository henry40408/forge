(() => {
  const pickPage = document.querySelector("input[data-pick-page]");
  const form = pickPage?.closest("form");
  const count = form?.querySelector("[data-pick-count]");
  if (!count) {
    return;
  }
  const rows = [...form.querySelectorAll('input[type="checkbox"][name="id"]')];
  if (rows.some((row) => row.disabled)) {
    return;
  }

  const countText = (picked) =>
    picked === 0 ? count.dataset.none : count.dataset.some.replace("{n}", String(picked));

  const showPicked = () => {
    const picked = rows.filter((row) => row.checked).length;
    pickPage.checked = picked === rows.length;
    pickPage.indeterminate = picked > 0 && picked < rows.length;
    count.textContent = countText(picked);
  };

  form.addEventListener("change", (event) => {
    if (event.target === pickPage) {
      rows.forEach((row) => {
        row.checked = pickPage.checked;
      });
    }
    showPicked();
  });
  form.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && event.target.type === "checkbox") {
      event.preventDefault();
    }
  });
  window.addEventListener("pageshow", showPicked);

  pickPage.hidden = false;
  count.hidden = false;
  showPicked();
})();

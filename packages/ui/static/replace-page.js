(() => {
  let sent = false;
  let leaving = false;

  const show = (page) => {
    const isAlreadyOpen =
      page.pathname === location.pathname && page.search === location.search;
    location.replace(page);
    if (page.hash && isAlreadyOpen) {
      location.reload();
    }
  };

  const answerTo = async (form) => {
    try {
      return await fetch(form.action, { method: "POST" });
    } catch {
      return null;
    }
  };

  const send = async (form, button) => {
    const answer = await answerTo(form);
    if (leaving) {
      return;
    }
    if (!answer) {
      form.removeAttribute("data-replace-page");
      button.disabled = false;
      return;
    }
    if (!answer.ok || !answer.redirected) {
      form.submit();
      return;
    }
    const page = new URL(answer.url);
    if (page.search) {
      page.hash = form.dataset.replacePage;
    }
    show(page);
  };

  document.querySelectorAll("form[data-replace-page]").forEach((form) => {
    form.addEventListener("submit", (event) => {
      if (!form.hasAttribute("data-replace-page")) {
        return;
      }
      event.preventDefault();
      event.submitter.disabled = true;
      sent = true;
      send(form, event.submitter);
    });
  });
  ["beforeunload", "pagehide"].forEach((name) => {
    window.addEventListener(name, () => {
      leaving = true;
    });
  });
  window.addEventListener("pageshow", (event) => {
    if (event.persisted && sent) {
      location.reload();
    }
  });
})();

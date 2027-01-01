// Shows which page you are on while you scroll. Everything else works without this.
(() => {
  let now = "";
  const tell = () => {
    const pages = [...document.querySelectorAll("[data-page]")];
    if (!pages.length) return;
    // The last page that reached the middle of the window.
    const middle = innerHeight / 2;
    const page = pages.filter((page) => page.getBoundingClientRect().top <= middle).pop() ?? pages[0];
    const number = page.id;
    if (number === now) return;
    now = number;
    const mark = (link, on) => on ? link.setAttribute("aria-current", "page") : link.removeAttribute("aria-current");
    document.querySelectorAll(".pages ol a").forEach((link) => mark(link, link.hash === "#" + number));
    const count = document.querySelector(".turn span");
    if (count) count.textContent = `${number} / ${pages.length}`;
    const turn = (name, to) => {
      const link = document.querySelector(name);
      if (!link) return;
      link.style.visibility = to >= 1 && to <= pages.length ? "" : "hidden";
      link.hash = to;
    };
    turn(".before", +number - 1);
    turn(".after", +number + 1);
    // Another language opens at the same page.
    document.querySelectorAll(".languages a").forEach((link) => (link.hash = number));
  };
  let waiting = false;
  const soon = () => {
    if (waiting) return;
    waiting = true;
    requestAnimationFrame(() => { waiting = false; tell(); });
  };
  addEventListener("scroll", soon, { passive: true });
  addEventListener("resize", soon);
  // New content came in.
  document.addEventListener("htmx:afterSettle", () => { now = ""; tell(); });
  tell();
})();

// Renders the Markdown embedded in documentation.html. Addresses are #page or #page/section-slug.
(function () {
  var pages = Array.prototype.map.call(document.querySelectorAll('script[type="text/markdown"]'), function (el) {
    return { id: el.dataset.id, title: el.dataset.title, group: el.dataset.group, markdown: el.textContent.trim().replace(/<\\\/(script)/gi, "</$1") };
  });
  var nav = document.getElementById("pages");
  var body = document.getElementById("doc");
  var toc = document.getElementById("toc");
  var step = document.getElementById("step");
  var search = document.getElementById("search");
  var copy = document.getElementById("copy-page");
  if (!pages.length) return;
  var current = null;

  function slug(text) {
    return text.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
  }
  function link(href, text) {
    var a = document.createElement("a");
    a.href = href;
    a.textContent = text;
    return a;
  }
  function heading(text) {
    var h = document.createElement("h2");
    h.textContent = text;
    return h;
  }

  function list() {
    var words = search.value.toLowerCase().split(/\s+/).filter(Boolean);
    var group = null;
    nav.replaceChildren();
    pages.forEach(function (page) {
      var text = (page.title + " " + page.markdown).toLowerCase();
      if (!words.every(function (w) { return text.indexOf(w) !== -1; })) return;
      if (page.group !== group) nav.appendChild(heading((group = page.group)));
      var a = link("#" + page.id, page.title);
      if (page === current) a.setAttribute("aria-current", "page");
      nav.appendChild(a);
    });
    if (!nav.firstChild) nav.appendChild(heading("No matches"));
  }

  function render(page) {
    current = page;
    document.title = page.title + " · Rendrix documentation";
    document.getElementById("raw").href = "reference/" + page.id + ".md";
    if (window.marked) {
      // Trusted repository content.
      body.innerHTML = marked.parse(page.markdown);
    } else {
      var source = document.createElement("pre");
      source.textContent = page.markdown;
      body.replaceChildren(source);
    }
    toc.replaceChildren(heading("On this page"));
    body.querySelectorAll("h2, h3").forEach(function (h) {
      h.id = slug(h.textContent);
      if (h.tagName === "H2") toc.appendChild(link("#" + page.id + "/" + h.id, h.textContent));
    });
    toc.hidden = toc.children.length < 2;
    body.querySelectorAll("a[href]").forEach(function (a) {
      var m = /^([a-z-]+)\.md(?:#(.+))?$/.exec(a.getAttribute("href"));
      if (m) a.setAttribute("href", "#" + m[1] + (m[2] ? "/" + m[2] : ""));
    });
    var at = pages.indexOf(page);
    step.replaceChildren();
    if (pages[at - 1]) step.appendChild(link("#" + pages[at - 1].id, "← " + pages[at - 1].title));
    if (pages[at + 1]) step.appendChild(link("#" + pages[at + 1].id, pages[at + 1].title + " →"));
    list();
  }

  function route() {
    var parts = location.hash.slice(1).split("/");
    var page = pages.filter(function (p) { return p.id === parts[0]; })[0] || pages[0];
    var changed = page !== current;
    if (changed) render(page);
    var target = parts[1] && document.getElementById(parts[1]);
    if (target) target.scrollIntoView();
    else if (changed) window.scrollTo({ top: 0, behavior: "instant" });
  }

  search.addEventListener("input", list);
  search.addEventListener("keydown", function (e) {
    var first = e.key === "Enter" && nav.querySelector("a");
    if (first) location.hash = first.getAttribute("href");
  });
  copy.addEventListener("click", function () {
    var label = "Copy page as Markdown";
    function done(text) {
      copy.textContent = text;
      setTimeout(function () { copy.textContent = label; }, 1500);
    }
    if (!navigator.clipboard) return done("Use Raw Markdown");
    navigator.clipboard.writeText(current.markdown).then(
      function () { done("Copied"); },
      function () { done("Use Raw Markdown"); }
    );
  });
  document.querySelector("[data-skip]").addEventListener("click", function (e) {
    e.preventDefault();
    body.focus();
  });
  window.addEventListener("hashchange", route);
  route();
})();

// Renders CHANGELOG.md (read straight from the repository's main branch).
// Each "## [1.2.3] - 2026-01-31" heading becomes a release with the anchor #v1.2.3,
// which is the link `pp update` prints.
(function () {
  "use strict";
  var box = document.getElementById("releases");

  function esc(s) {
    return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }
  function inline(s) {
    return esc(s)
      .replace(/`([^`]+)`/g, "<code>$1</code>")
      .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
      .replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+|[\w./#-]+)\)/g, '<a href="$2">$1</a>');
  }
  function formatDate(iso) {
    var d = new Date(iso + "T00:00:00Z");
    if (isNaN(d)) return iso;
    return d.toLocaleDateString(undefined, { year: "numeric", month: "long", day: "numeric", timeZone: "UTC" });
  }

  function render(md) {
    var releases = [];
    var cur = null;
    md.replace(/\r\n?/g, "\n").split("\n").forEach(function (line) {
      var h = /^## \[([^\]]+)\](?:\s*-\s*(\S+))?/.exec(line);
      if (h) { cur = { version: h[1], date: h[2] || "", lines: [] }; releases.push(cur); return; }
      if (cur) cur.lines.push(line);
    });
    if (!releases.length) { box.innerHTML = "<p>No releases yet.</p>"; return; }

    box.innerHTML = releases.map(function (r, i) {
      var html = "", inList = false, para = [];
      function flushPara() { if (para.length) { html += "<p>" + inline(para.join(" ")) + "</p>"; para = []; } }
      function closeList() { if (inList) { html += "</ul>"; inList = false; } }
      r.lines.forEach(function (l) {
        var t = l.trim();
        if (/^### /.test(t)) { flushPara(); closeList(); html += "<h3>" + inline(t.slice(4)) + "</h3>"; }
        else if (/^[-*] /.test(t)) { flushPara(); if (!inList) { html += "<ul>"; inList = true; } html += "<li>" + inline(t.slice(2)) + "</li>"; }
        else if (t === "") { flushPara(); closeList(); }
        else { closeList(); para.push(t); }
      });
      flushPara(); closeList();
      var id = "v" + r.version;
      return '<article class="release" id="' + esc(id) + '">' +
        '<div><h2><a href="#' + esc(id) + '">' + esc(r.version) + "</a></h2>" +
        (r.date ? '<time datetime="' + esc(r.date) + '">' + esc(formatDate(r.date)) + "</time>" : "") +
        (i === 0 ? '<span class="latest">Latest</span>' : "") +
        '</div><div class="notes">' + html + "</div></article>";
    }).join("");

    // The content arrived after load, so jump to the requested version now.
    if (location.hash) {
      var target = document.getElementById(location.hash.slice(1));
      if (target) target.scrollIntoView();
    }
  }

  fetch("https://raw.githubusercontent.com/snyype/promptpad/main/CHANGELOG.md", { cache: "no-cache" })
    .then(function (r) { if (!r.ok) throw new Error(r.status); return r.text(); })
    .then(render)
    .catch(function () {
      box.innerHTML = '<p>The changelog didn\'t load. Read it on <a href="https://github.com/snyype/promptpad/blob/main/CHANGELOG.md">GitHub</a> instead.</p>';
    });
})();

// promptpad site: install command per OS, copy buttons, latest version, and a
// small live copy of the pp editor (Enter adds a line, Ctrl+S sends).
(function () {
  "use strict";

  // ---- install command for this OS -------------------------------------------
  var CMDS = {
    unix: "curl -fsSL https://snyype.github.io/promptpad/install.sh | sh",
    windows: "irm https://snyype.github.io/promptpad/install.ps1 | iex"
  };
  var platform = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent;
  var detected = /win/i.test(platform) ? "windows" : "unix";
  var cmdBox = document.querySelector(".cmd");
  var cmdText = document.getElementById("install-cmd");
  var tabs = document.querySelectorAll(".os-tabs button");

  function selectOs(os) {
    tabs.forEach(function (t) { t.setAttribute("aria-selected", String(t.dataset.os === os)); });
    if (cmdBox) cmdBox.dataset.os = os;
    if (cmdText) cmdText.textContent = CMDS[os];
  }
  tabs.forEach(function (t) { t.addEventListener("click", function () { selectOs(t.dataset.os); }); });
  if (cmdText) selectOs(detected);

  // ---- copy buttons ------------------------------------------------------------
  document.querySelectorAll("[data-copy]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var text = document.querySelector(btn.dataset.copy).textContent;
      var done = function () {
        btn.textContent = "Copied";
        setTimeout(function () { btn.textContent = "Copy"; }, 1600);
      };
      if (navigator.clipboard) navigator.clipboard.writeText(text).then(done, function () {});
    });
  });

  // ---- latest version in the nav --------------------------------------------------
  var vlink = document.getElementById("version-link");
  if (vlink) {
    fetch("https://api.github.com/repos/snyype/promptpad/releases/latest")
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (j) {
        if (j && j.tag_name) {
          vlink.textContent = "Changelog (" + j.tag_name + ")";
          vlink.href = "changelog.html#" + j.tag_name;
        }
      })
      .catch(function () {});
  }

  // ---- live editor demo ----------------------------------------------------------
  var ta = document.getElementById("demo");
  if (!ta) return;
  var gutter = document.getElementById("gutter");
  var status = document.getElementById("demo-status");
  var sendBtn = document.getElementById("demo-send");
  var LIST = /^( *)([-*+]|\d{1,4}[.)])( +)(\[[ xX]\] +)?/;
  var enters = 0;

  function say(text, quiet) {
    status.textContent = text;
    status.classList.toggle("quiet", !!quiet);
  }

  function renumber() {
    var n = ta.value.split("\n").length;
    var out = [];
    for (var i = 1; i <= n; i++) out.push(i);
    gutter.textContent = out.join("\n");
    gutter.scrollTop = ta.scrollTop;
  }

  // execCommand keeps the browser's own undo history (Ctrl+Z) working.
  function insert(text) {
    if (!document.execCommand("insertText", false, text)) {
      var s = ta.selectionStart, e = ta.selectionEnd;
      ta.setRangeText(text, s, e, "end");
    }
    renumber();
  }

  function lineAt(pos) {
    var start = ta.value.lastIndexOf("\n", pos - 1) + 1;
    var end = ta.value.indexOf("\n", pos);
    if (end < 0) end = ta.value.length;
    return { start: start, end: end, text: ta.value.slice(start, end) };
  }

  function newline() {
    var pos = ta.selectionStart;
    var line = lineAt(pos);
    var m = LIST.exec(line.text);
    if (m && pos - line.start >= m[0].length) {
      if (line.text.slice(m[0].length).trim() === "") {
        // Enter on an empty item ends the list.
        ta.setSelectionRange(line.start, line.end);
        insert("");
        return "Enter on an empty item ended the list.";
      }
      var mk = m[2];
      if (/^\d/.test(mk)) mk = (parseInt(mk, 10) + 1) + mk.slice(-1);
      insert("\n" + m[1] + mk + m[3] + (m[4] ? "[ ] " : ""));
      return "Enter added a line and continued the list. Nothing was sent.";
    }
    insert("\n");
    return "Enter added a line. Nothing was sent.";
  }

  function toggleBullet() {
    var line = lineAt(ta.selectionStart);
    var m = LIST.exec(line.text);
    var next = m && /[-*+]/.test(m[2]) ? m[1] + line.text.slice(m[0].length) : "- " + line.text;
    ta.setSelectionRange(line.start, line.end);
    insert(next);
  }

  function send() {
    if (!ta.value.trim()) {
      say("Nothing to send yet. Write a prompt first.");
      return;
    }
    var lines = ta.value.split("\n").length;
    ta.focus();
    ta.select();
    insert("");
    say("Sent " + lines + " lines to Claude Code with the think-first template. Ctrl+Z brings it back.");
  }

  ta.addEventListener("keydown", function (e) {
    var mod = e.ctrlKey || e.metaKey;
    if (e.key === "Enter" && !mod && !e.altKey && !e.shiftKey) {
      e.preventDefault();
      enters++;
      say(newline(), enters > 3);
    } else if (mod && (e.key === "s" || e.key === "S")) {
      e.preventDefault();
      send();
    } else if (mod && (e.key === "b" || e.key === "B")) {
      e.preventDefault();
      toggleBullet();
    } else if (e.key === "Tab" && !mod) {
      var line = lineAt(ta.selectionStart);
      if (LIST.test(line.text)) {
        e.preventDefault();
        var pos = ta.selectionStart;
        if (e.shiftKey) {
          if (/^ {2}/.test(line.text)) {
            ta.setSelectionRange(line.start, line.start + 2);
            insert("");
            ta.setSelectionRange(pos - 2, pos - 2);
          }
        } else {
          ta.setSelectionRange(line.start, line.start);
          insert("  ");
          ta.setSelectionRange(pos + 2, pos + 2);
        }
      }
      // Tab on a plain line moves focus on, so keyboard users aren't trapped.
    }
  });
  ta.addEventListener("input", renumber);
  ta.addEventListener("scroll", function () { gutter.scrollTop = ta.scrollTop; });
  sendBtn.addEventListener("click", send);

  renumber();
  ta.setSelectionRange(ta.value.length, ta.value.length);
})();

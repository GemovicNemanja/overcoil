// Key settings. Stream Deck calls connectElgatoStreamDeckSocket once the page has loaded. The page
// asks the plugin for its view and renders it; it stores only the command's ID and the show-run
// choice in the key's settings, which Stream Deck keeps as plain text and puts in exported
// profiles. A classic script, since a page Stream Deck loads from a file may not import modules.
"use strict";

(function () {
  var socket = null;
  var action = null;
  var uuid = null;
  var settings = {};

  function byId(id) {
    return document.getElementById(id);
  }

  function send(message) {
    socket.send(JSON.stringify(message));
  }

  function toPlugin(type) {
    send({ event: "sendToPlugin", action: action.action, context: uuid, payload: { type: type } });
  }

  function save() {
    send({ event: "setSettings", context: uuid, payload: settings });
  }

  function show(id, text) {
    var element = byId(id);
    element.hidden = text === null || text === undefined;
    if (!element.hidden) element.textContent = text;
  }

  function render(view) {
    byId("title").textContent = view.title;
    byId("subtitle").textContent = view.subtitle;
    byId("preview").className = view.connected ? "preview connected" : "preview";
    show("connect", view.connect && view.connect.label);
    show("code", view.waiting && view.waiting.code);
    var command = view.command;
    byId("command-field").hidden = command === null;
    if (command !== null) {
      byId("command-label").textContent = command.label;
      var select = byId("command");
      select.replaceChildren(new Option(command.placeholder, ""));
      command.options.forEach(function (option) {
        var element = new Option(option.text, option.id);
        element.disabled = option.disabled;
        select.add(element);
      });
      select.value = command.selected;
      show("command-line", command.line);
    }
    show("empty", view.empty);
    byId("show-run-field").hidden = view.showRun === null;
    if (view.showRun !== null) {
      byId("show-run-title").textContent = view.showRun.title;
      byId("show-run-detail").textContent = view.showRun.detail;
      byId("show-run").checked = view.showRun.on;
    }
    byId("refused").hidden = view.refusal === null;
    if (view.refusal !== null) byId("refused-text").textContent = view.refusal;
    // Connecting and waiting set their few blocks closer, with no rule over the note.
    var asking = Boolean(view.connect || view.waiting);
    byId("fields").className = asking ? "fields tight" : "fields";
    byId("note").className = asking ? "note plain" : "note";
    show("note", (view.connect && view.connect.note) || (view.waiting && view.waiting.note) || view.note);
  }

  window.connectElgatoStreamDeckSocket = function (port, inUuid, registerEvent, info, actionInfo) {
    action = JSON.parse(actionInfo);
    uuid = inUuid;
    settings = (action.payload && action.payload.settings) || {};
    socket = new WebSocket("ws://127.0.0.1:" + port);
    socket.addEventListener("open", function () {
      send({ event: registerEvent, uuid: uuid });
      toPlugin("refresh");
    });
    socket.addEventListener("message", function (message) {
      var event = JSON.parse(message.data);
      if (event.event === "sendToPropertyInspector" && event.payload && event.payload.type === "view") {
        render(event.payload);
      }
    });
    byId("command").addEventListener("change", function (change) {
      settings = Object.assign({}, settings, { command_id: change.target.value || undefined });
      save();
    });
    byId("show-run").addEventListener("change", function (change) {
      settings = Object.assign({}, settings, { show_run: change.target.checked });
      save();
    });
    byId("connect").addEventListener("click", function () {
      toPlugin("connect");
    });
  };
})();

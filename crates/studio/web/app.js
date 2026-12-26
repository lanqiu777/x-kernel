"use strict";

const byId = id => document.getElementById(id);
const names = {
  ready: "就绪", running: "运行中", paused: "已暂停", joining: "等待子任务", waiting: "等待消息",
  done: "已完成", failed: "失败", cancelled: "已取消", offline: "待恢复",
};
const terminal = state => ["failed", "done", "cancelled"].includes(state);
const input = byId("text");
const target = byId("target");
const drawer = byId("drawer");
const narrow = matchMedia("(max-width: 820px)");
const drafts = new Map();
let selected = "";
let detail = null;
let sessions = [];
let busy = false;
let connected = false;
let panel = "";
let revision = 0;
let timer;
let listKey;
let panelKey;
let messageKey;
let optionsKey;
let nextAction = "send";

function credentials() {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  if (location.hash) history.replaceState(null, "", location.pathname);
  try {
    if (token) sessionStorage.setItem("studio-token", token);
    return token || sessionStorage.getItem("studio-token");
  } catch {
    return token;
  }
}
const token = credentials();

async function request(path = "", payload) {
  if (!token) throw Error("请从终端打开包含访问令牌的完整链接。");
  const options = { headers: { Authorization: "Bearer " + token }, cache: "no-store" };
  if (payload) {
    options.method = "POST";
    options.headers["Content-Type"] = "application/json";
    options.body = JSON.stringify(payload);
  }
  const response = await fetch("/api/sessions" + path, options);
  if (response.status === 401 || response.status === 403) {
    throw Error("无法授权，请从终端重新打开会话台链接。");
  }
  const data = await response.json();
  if (!response.ok) throw Error(data.error || "操作失败，请检查本地服务。");
  return data;
}

function el(tag, text, cls) {
  const item = document.createElement(tag);
  item.textContent = text;
  if (cls) item.className = cls;
  return item;
}
function note(id, text = "") {
  const box = byId(id);
  if (box.textContent !== text) box.textContent = text;
  box.hidden = !text;
}
function setConnected(ok) {
  connected = ok;
  byId("light").className = "dot " + (ok ? "running" : "failed");
  byId("connection").textContent = ok ? "本地服务已连接" : "本地服务未连接";
}
function time(seconds) {
  return new Date(seconds * 1000).toLocaleString("zh-CN", { hour12: false });
}
function renderSessions() {
  const search = byId("search").value.trim().toLowerCase();
  const key = JSON.stringify([sessions, search, selected]);
  if (key === listKey) return;
  listKey = key;
  const nav = byId("sessions");
  const focus = nav.contains(document.activeElement) && document.activeElement.dataset.id;
  const rows = sessions.filter(s => s.title.toLowerCase().includes(search)).map(s => {
    const row = el("button", "");
    row.dataset.id = s.id;
    row.title = [s.title, names[s.status], time(s.updated)].join(" · ");
    row.setAttribute("aria-current", String(selected === s.id));
    row.setAttribute("aria-label", s.title + "，" + names[s.status]);
    row.append(el("span", "", "dot " + s.status), el("span", s.title, "entry"));
    row.onclick = () => choose(s.id);
    return row;
  });
  nav.replaceChildren(...rows);
  if (!rows.length) nav.append(el("p", search ? "没有匹配的会话" : "暂无会话记录", "empty"));
  if (focus) rows.find(row => row.dataset.id === focus)?.focus({ preventScroll: true });
}

function renderMessages() {
  const feed = byId("feed");
  const messages = detail?.messages || [];
  const key = JSON.stringify([selected, messages]);
  const changed = key !== messageKey;
  const atBottom = messageKey === undefined || feed.scrollHeight - feed.clientHeight - feed.scrollTop < 80;
  if (changed) {
    messageKey = key;
    const log = byId("messages");
    let index = 0;
    while (index < messages.length && index < log.children.length) {
      const row = log.children[index];
      if (!row.classList.contains(messages[index].role) || row.lastChild.textContent !== messages[index].text) break;
      index++;
    }
    while (log.children.length > index) log.lastChild.remove();
    for (const { role, text } of messages.slice(index)) {
      const user = role === "user";
      const row = el("article", "", "message " + (user ? "user" : "assistant"));
      row.setAttribute("aria-label", user ? "你" : "x-kernel");
      if (!user) row.append(el("div", "x-kernel", "label"));
      row.append(el("p", text));
      log.append(row);
    }
  }
  const hints = {
    running: "正在执行任务…", offline: "会话已离线，恢复后可以继续。",
    waiting: "等待你的消息。", paused: "恢复后将继续调度。", cancelled: "任务已取消。",
  };
  note("progress", detail ? hints[detail.status] : "正在读取会话…");
  note("failure", detail?.error || (detail?.status === "failed" ? "执行失败，请查看事件记录。" : ""));
  if (changed && atBottom) requestAnimationFrame(() => { feed.scrollTop = feed.scrollHeight; });
}

function recipient() {
  return detail?.agents.find(agent => String(agent.id) === target.value);
}
function controls() {
  const status = detail?.status;
  const active = detail && !terminal(status) && status !== "offline";
  const disabled = busy || !connected;
  const available = active ? detail.agents.filter(a => !terminal(a.status)) : [];
  const key = JSON.stringify([selected, available.map(a => [a.id, a.role])]);
  if (optionsKey !== key) {
    const old = target.value;
    optionsKey = key;
    target.replaceChildren(...available.map(a => new Option(a.role + " #" + a.id, a.id)));
    if (available.some(a => String(a.id) === old)) target.value = old;
  }
  const agent = recipient();
  nextAction = agent?.paused || agent?.status === "paused" ? "resume" : "pause";
  byId("pause").textContent = nextAction === "resume" ? "继续" : "暂停";
  byId("pause").hidden = byId("cancel").hidden = byId("recipient").hidden = !agent;
  byId("restore").hidden = status !== "offline";
  byId("again").hidden = !["failed", "cancelled"].includes(status);
  byId("sessionActions").hidden = !detail || status === "done";
  for (const button of byId("sessionActions").querySelectorAll("button,select")) button.disabled = disabled;
  const visible = !selected || status === "done" || !!agent;
  byId("composer").hidden = !visible;
  input.readOnly = busy;
  input.placeholder = !selected ? "输入任务或问题…" : status === "done" ? "继续追问…" : "为所选 Agent 补充信息…";
  byId("send").disabled = disabled || !visible || !input.value.trim();
  byId("create").disabled = busy;
}

function render() {
  byId("main").classList.toggle("blank", !selected);
  byId("welcome").hidden = byId("examples").hidden = !!selected;
  byId("feed").hidden = !selected;
  byId("title").textContent = selected ? detail?.title || "加载会话" : "新会话";
  byId("inspect").hidden = !detail;
  note("status", names[detail?.status]);
  byId("status").className = detail?.status || "";
  if (detail) byId("agentCount").textContent = "Agent " + detail.agents.length;
  renderSessions();
  controls();
  renderMessages();
}

function renderDrawer(events) {
  if (!drawer.open || !detail) return;
  const content = byId("panel");
  const key = JSON.stringify(panel === "trace" ? events : [detail.tokens, detail.agents]);
  if (panelKey === key) return;
  panelKey = key;
  content.replaceChildren();
  if (panel === "trace") {
    if (!events.length) content.append(el("p", "暂无事件"));
    for (const e of events.slice().reverse()) {
      const row = el("div", "", "record");
      row.append(el("code", "#" + e.seq + "  " + e.event),
        el("div", time(e.time) + (e.agent ? " · Agent " + e.agent + " · 回合 " + e.turn : ""), "label"));
      content.append(row);
    }
    return;
  }
  content.append(el("p", "已记录 " + detail.tokens.toLocaleString() + " tokens"));
  for (const a of detail.agents) {
    const row = el("div", "", "record");
    const state = a.paused && !terminal(a.status) ? "paused" : a.status;
    row.append(el("strong", a.role + " #" + a.id + " · " + (names[state] || state)),
      el("div", (a.parent ? "上级 #" + a.parent : "主 Agent") + " · " + a.turns + " 回合", "label"));
    if ([...target.options].some(option => Number(option.value) === a.id)) {
      const button = el("button", "选择此 Agent");
      button.onclick = () => {
        target.value = String(a.id);
        drawer.close();
        controls();
        input.focus();
      };
      row.append(button);
    }
    content.append(row);
  }
}

async function refresh() {
  clearTimeout(timer);
  if (busy) return;
  const version = ++revision;
  const path = "/" + encodeURIComponent(selected);
  try {
    const [list, current, events] = await Promise.all([
      request(), selected && request(path), drawer.open && panel === "trace" && request(path + "/trace"),
    ]);
    if (version !== revision) return;
    sessions = list.sessions;
    detail = current || null;
    byId("model").textContent = list.model;
    if (!connected) note("warning");
    setConnected(true);
    render();
    renderDrawer(events);
  } catch (error) {
    if (version !== revision) return;
    setConnected(false);
    note("warning", error.message);
    controls();
  } finally {
    if (version === revision && token) {
      const active = detail && !terminal(detail.status);
      timer = setTimeout(refresh, active && !document.hidden ? 1500 : 5000);
    }
  }
}

function toggleMenu(open) {
  document.body.classList.toggle("open", open);
  byId("main").inert = open;
  if (open) byId("dismiss").focus();
  else if (narrow.matches) byId("menu").focus();
}

function choose(id) {
  if (busy) return;
  drafts.set(selected, input.value);
  selected = id;
  detail = null;
  optionsKey = messageKey = undefined;
  target.replaceChildren();
  byId("search").value = "";
  input.value = drafts.get(id) || "";
  note("warning");
  toggleMenu(false);
  render();
  if (!id) input.focus();
  refresh();
}

async function submit(action) {
  if (busy || !connected) return;
  const id = selected;
  const agent = recipient()?.id || 1;
  const text = input.value.trim();
  if (action === "send" && (!text || byId("composer").hidden)) return;
  if (action === "cancel" && !confirm("确认取消 Agent #" + agent + " 及其子任务？")) return;
  const body = id ? { action, agent } : {};
  if (action === "send") body.text = text;
  busy = true;
  revision++;
  note("warning");
  controls();
  try {
    const result = await request(id ? "/" + encodeURIComponent(id) : "", body);
    if (action === "send") input.value = "";
    busy = false;
    if (!id) return choose(result.id);
    if (action === "send") byId("feed").scrollTop = byId("feed").scrollHeight;
  } catch (error) {
    note("warning", error.message);
  } finally {
    busy = false;
    controls();
    if (selected === id) refresh();
  }
}

function inspect(tab) {
  panel = tab;
  panelKey = null;
  byId("panelTitle").textContent = tab === "trace" ? "运行事件" : "Agent 状态";
  byId("panel").replaceChildren(el("p", "正在读取…"));
  drawer.showModal();
  refresh();
}

byId("agents").onclick = () => inspect("agents");
byId("trace").onclick = () => inspect("trace");
byId("exit").onclick = () => drawer.close();
byId("menu").onclick = () => toggleMenu(true);
byId("dismiss").onclick = () => toggleMenu(false);
narrow.onchange = () => toggleMenu(false);
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && document.body.classList.contains("open")) toggleMenu(false);
});
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
byId("create").onclick = byId("again").onclick = () => choose("");
byId("search").oninput = renderSessions;
target.onchange = controls;
byId("pause").onclick = () => submit(nextAction);
byId("cancel").onclick = () => submit("cancel");
byId("restore").onclick = () => submit("restore");
input.oninput = () => { byId("send").disabled = busy || !connected || !input.value.trim(); };
input.onkeydown = event => {
  if (event.key === "Enter" && !event.shiftKey && !event.isComposing && event.keyCode !== 229) {
    event.preventDefault();
    byId("composer").requestSubmit();
  }
};
byId("composer").onsubmit = event => {
  event.preventDefault();
  submit("send");
};
for (const example of byId("examples").children) {
  example.onclick = () => {
    input.value = example.dataset.task;
    controls();
    input.focus();
  };
}
refresh();

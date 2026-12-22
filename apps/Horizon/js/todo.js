import { $, h, today, uid } from './state.js';
import { Store } from './store.js';
import { registerPanel, registerShortcut, showMenu, toast, togglePanel } from './ui.js';

const BUILTIN_LISTS = [{ id: 'today', name: 'Today' }, { id: 'inbox', name: 'Inbox' }];

let todos = [];
let lists = BUILTIN_LISTS;
let active = 'today';
let dragId = null;

const doneToday = (t) => t.doneAt && new Date(t.doneAt).toLocaleDateString('en-CA') === today();
const listName = (id) => lists.find((l) => l.id === id)?.name ?? 'Inbox';
const saveTodos = () => Store.set('todos', todos, 'local');
const saveLists = () => Store.set('todoLists', lists, 'local');

async function load() {
  todos = await Store.get('todos', null, 'local');
  if (!todos) { // v0.1 kept a flat list in sync storage
    const old = await Store.get('todos', [], 'sync');
    todos = old.map((t) => ({ ...t, list: 'today', doneAt: t.done ? Date.now() : null }));
    await saveTodos();
  }
  lists = await Store.get('todoLists', BUILTIN_LISTS, 'local');
  active = await Store.get('todoActive', 'today', 'local');
  if (active !== 'done' && !lists.some((l) => l.id === active)) active = 'today';
}

function setActive(id) {
  active = id;
  Store.set('todoActive', id, 'local');
  render();
}

function update(fn) {
  fn();
  saveTodos();
  render();
}

function render() {
  renderTabs();
  const isDone = active === 'done';
  const items = isDone
    ? todos.filter((t) => t.done).sort((a, b) => b.doneAt - a.doneAt)
    : todos.filter((t) => t.list === active && (!t.done || doneToday(t)));
  $('todoList').replaceChildren(...items.map(itemEl));
  const open = items.filter((t) => !t.done).length;
  $('todoCount').textContent = isDone ? `${items.length} done` : open ? `${open} to do` : '';
  $('todoEmpty').textContent = isDone ? 'Nothing completed yet.' : 'Nothing here yet. Add a todo below.';
  $('todoEmpty').classList.toggle('hidden', items.length > 0);
  $('todoClearDone').textContent = isDone ? 'Clear all completed' : 'Clear completed';
  $('todoClearDone').classList.toggle('hidden', !items.some((t) => t.done));
  $('todoForm').classList.toggle('hidden', isDone);
  const openToday = todos.filter((t) => t.list === 'today' && !t.done).length;
  $('todoBtn').textContent = openToday ? `Todo · ${openToday}` : 'Todo';
}

function renderTabs() {
  const tabs = [...lists, { id: 'done', name: 'Done' }];
  $('todoTabs').replaceChildren(
    ...tabs.map((l) => h('button', {
      class: `tab${l.id === active ? ' active' : ''}`,
      title: l.id === 'done' ? '' : 'Right-click to rename or delete',
      onclick: () => setActive(l.id),
      oncontextmenu: (e) => {
        if (l.id === 'done') return;
        e.preventDefault();
        listMenu(e.currentTarget, l);
      },
    }, l.name)),
    h('button', { class: 'tab add', title: 'New list', 'aria-label': 'New list', onclick: addList }, '+'),
  );
}

function addList() {
  const name = prompt('New list name')?.trim();
  if (!name) return;
  const l = { id: uid(), name };
  lists = [...lists, l];
  saveLists();
  setActive(l.id);
}

function listMenu(anchor, l) {
  const items = [{
    label: 'Rename',
    onClick: () => {
      const name = prompt('Rename list', l.name)?.trim();
      if (!name) return;
      l.name = name;
      saveLists();
      render();
    },
  }];
  if (!BUILTIN_LISTS.some((b) => b.id === l.id)) {
    items.push({
      label: 'Delete list',
      danger: true,
      onClick: () => {
        if (!confirm(`Delete "${l.name}"? Its todos move to Inbox.`)) return;
        lists = lists.filter((x) => x.id !== l.id);
        for (const t of todos) if (t.list === l.id) t.list = 'inbox';
        saveLists();
        if (active === l.id) active = 'inbox';
        update(() => {});
      },
    });
  }
  showMenu(anchor, items);
}

function itemEl(t) {
  const li = h('li', { class: t.done ? 'done' : '', draggable: active !== 'done' });
  const cb = h('input', {
    type: 'checkbox', class: 'check', checked: t.done, 'aria-label': 'Done',
    onchange: () => update(() => { t.done = cb.checked; t.doneAt = cb.checked ? Date.now() : null; }),
  });
  const text = h('span', { class: 'grow', ondblclick: () => edit(li, t) }, t.text);
  const more = h('button', { class: 'icon-btn del', 'aria-label': 'Todo options', onclick: (e) => itemMenu(e.currentTarget, t, li) }, '⋯');
  li.append(cb, text, active === 'done' ? h('span', { class: 'tag' }, listName(t.list)) : '', more);

  li.addEventListener('dragstart', (e) => {
    dragId = t.id;
    li.classList.add('dragging');
    e.dataTransfer.effectAllowed = 'move';
  });
  li.addEventListener('dragend', () => { dragId = null; li.classList.remove('dragging'); });
  li.addEventListener('dragover', (e) => {
    if (!dragId || dragId === t.id) return;
    e.preventDefault();
    li.classList.add('drop');
  });
  li.addEventListener('dragleave', () => li.classList.remove('drop'));
  li.addEventListener('drop', (e) => {
    e.preventDefault();
    li.classList.remove('drop');
    reorder(dragId, t.id);
  });
  return li;
}

function reorder(fromId, toId) {
  const from = todos.findIndex((t) => t.id === fromId);
  const to = todos.findIndex((t) => t.id === toId);
  if (from < 0 || to < 0) return;
  update(() => {
    const [item] = todos.splice(from, 1);
    todos.splice(to, 0, item); // lands after the target when moving down, before it when moving up
  });
}

function itemMenu(anchor, t, li) {
  const moves = lists.filter((l) => l.id !== t.list).map((l) => ({
    label: `Move to ${l.name}`,
    onClick: () => update(() => { t.list = l.id; }),
  }));
  showMenu(anchor, [
    { label: 'Edit', onClick: () => edit(li, t) },
    ...moves,
    { label: 'Delete', danger: true, onClick: () => remove(t) },
  ]);
}

function edit(li, t) {
  const span = li.querySelector('.grow');
  const input = h('input', { class: 'grow inline-edit', value: t.text });
  span.replaceWith(input);
  li.draggable = false;
  input.focus();
  input.select();
  let finished = false;
  const finish = (save) => {
    if (finished) return;
    finished = true;
    const v = input.value.trim();
    if (save && v) update(() => { t.text = v; });
    else render();
  };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') finish(true);
    if (e.key === 'Escape') { e.stopPropagation(); finish(false); }
  });
  input.addEventListener('blur', () => finish(true));
}

function remove(t) {
  const idx = todos.indexOf(t);
  update(() => todos.splice(idx, 1));
  toast('Todo deleted', { label: 'Undo', onClick: () => update(() => todos.splice(idx, 0, t)) });
}

function clearCompleted() {
  const before = [...todos];
  const gone = (t) => t.done && (active === 'done' || t.list === active);
  update(() => { todos = todos.filter((t) => !gone(t)); });
  toast('Cleared completed todos', { label: 'Undo', onClick: () => update(() => { todos = before; }) });
}

export async function initTodos() {
  await load();
  $('todoForm').addEventListener('submit', (e) => {
    e.preventDefault();
    const text = $('todoInput').value.trim();
    if (!text) return;
    $('todoInput').value = '';
    const list = active === 'done' ? 'today' : active;
    update(() => todos.push({ id: uid(), text, list, done: false, doneAt: null, created: Date.now() }));
  });
  $('todoClearDone').addEventListener('click', clearCompleted);
  registerPanel('todo', 'todoBtn', 'todoPanel', () => $('todoInput').focus());
  registerShortcut('t', 'Todo list', () => togglePanel('todo'));
  Store.onChange(async (key, value, area) => {
    if (key === 'todos' && area === 'local' && value && JSON.stringify(value) !== JSON.stringify(todos)) {
      todos = value;
      render();
    }
  });
  window.addEventListener('newday', render);
  render();
}

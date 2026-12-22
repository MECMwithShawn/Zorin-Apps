import { $, h, uid } from './state.js';
import { Store } from './store.js';
import { registerPanel, registerShortcut, togglePanel, toast } from './ui.js';

let notes = [];
let activeId = null;
let saveTimer;

const title = (n) => n.text.trim().split('\n')[0].slice(0, 60) || 'New note';
const activeNote = () => notes.find((n) => n.id === activeId);

function save() {
  clearTimeout(saveTimer);
  $('notesStatus').textContent = 'Saving…';
  saveTimer = setTimeout(async () => {
    // Drop empty notes other than the one being edited.
    notes = notes.filter((n) => n.text.trim() || n.id === activeId);
    await Store.set('notes', notes.filter((n) => n.text.trim()), 'local');
    $('notesStatus').textContent = 'Saved';
  }, 400);
}

function renderList() {
  const sorted = [...notes].sort((a, b) => b.updated - a.updated);
  $('notesList').replaceChildren(...sorted.map((n) => h('li', {}, h('button', {
    class: n.id === activeId ? 'active' : '',
    onclick: () => select(n.id),
  }, h('span', { class: 'note-title' }, title(n)),
  h('span', { class: 'note-date' }, new Date(n.updated).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }))))));
}

function renderEditor() {
  const n = activeNote();
  $('notesText').value = n?.text ?? '';
  updateCount();
}

function updateCount() {
  const words = $('notesText').value.trim().split(/\s+/).filter(Boolean).length;
  $('notesCount').textContent = `${words} word${words === 1 ? '' : 's'}`;
}

function select(id) {
  activeId = id;
  renderList();
  renderEditor();
  $('notesText').focus();
}

function newNote() {
  const n = { id: uid(), text: '', created: Date.now(), updated: Date.now() };
  notes.push(n);
  select(n.id);
}

function deleteNote() {
  const n = activeNote();
  if (!n) return;
  const idx = notes.indexOf(n);
  notes.splice(idx, 1);
  activeId = [...notes].sort((a, b) => b.updated - a.updated)[0]?.id ?? null;
  if (!activeId) newNote();
  else { renderList(); renderEditor(); }
  save();
  if (n.text.trim()) {
    toast('Note deleted', {
      label: 'Undo',
      onClick: () => { notes.splice(idx, 0, n); select(n.id); save(); },
    });
  }
}

function onOpen() {
  if (!notes.length) newNote();
  else if (!activeNote()) select([...notes].sort((a, b) => b.updated - a.updated)[0].id);
  else { renderList(); renderEditor(); $('notesText').focus(); }
}

export async function initNotes() {
  notes = await Store.get('notes', [], 'local');
  $('notesText').addEventListener('input', () => {
    let n = activeNote();
    if (!n) { newNote(); n = activeNote(); }
    n.text = $('notesText').value;
    n.updated = Date.now();
    renderList();
    updateCount();
    save();
  });
  $('notesNew').addEventListener('click', newNote);
  $('notesDelete').addEventListener('click', deleteNote);
  registerPanel('notes', 'notesBtn', 'notesPanel', onOpen);
  registerShortcut('n', 'Notes', () => togglePanel('notes'));
}

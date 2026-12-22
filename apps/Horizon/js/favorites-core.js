// Editing the browser's favorites (bookmarks), shared by the new-tab page and the service worker (which does it
// for the favorites bar on websites). Changes go to the real Edge/Chrome favorites, so they sync like any other.

export const isEdgeBrowser = () => /\bEdg\//.test(navigator.userAgent);
export const manageUrl = () => (isEdgeBrowser() ? 'edge://favorites/' : 'chrome://bookmarks/');

async function barFolderId() {
  const [root] = await chrome.bookmarks.getTree();
  const bar = root.children.find((c) => c.folderType === 'bookmarks-bar') ?? root.children.find((c) => c.id === '1');
  return bar.id;
}

export async function addFavorite({ title, url }) {
  return chrome.bookmarks.create({ parentId: await barFolderId(), title: title || url, url });
}

export async function editFavorite(id, { title, url }) {
  const changes = {};
  if (title != null) changes.title = title;
  if (url != null) changes.url = url;
  return chrome.bookmarks.update(id, changes);
}

// Returns a snapshot that restoreFavorite() can put back exactly where it was, including a folder's contents.
export async function removeFavorite(id) {
  const [node] = await chrome.bookmarks.getSubTree(id);
  const slim = (n) => ({ title: n.title, url: n.url, children: n.children?.map(slim) });
  const snapshot = { parentId: node.parentId, index: node.index, node: slim(node) };
  if (node.url) await chrome.bookmarks.remove(id);
  else await chrome.bookmarks.removeTree(id);
  return snapshot;
}

export async function restoreFavorite({ parentId, index, node }) {
  const put = async (n, parent, at) => {
    const created = await chrome.bookmarks.create({ parentId: parent, index: at, title: n.title, url: n.url });
    if (!n.url) for (const child of n.children ?? []) await put(child, created.id);
  };
  await put(node, parentId, index);
}

export function normalizeFavoriteUrl(input) {
  const u = input.trim();
  if (!u) return '';
  return /^[a-z][a-z0-9+.-]*:/i.test(u) ? u : `https://${u}`;
}

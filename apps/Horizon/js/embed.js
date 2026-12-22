// Web apps that install a service worker (an offline copy of the app) once you use them. The browser then loads them
// from that copy, with their "don't show me inside another page" headers intact, so Horizon can't unblock them and the
// frame shows "refused to connect". They open in a normal tab instead.
const TAB_ONLY_APPS = [
  [/^outlook\.(live|office|office365)\.com$|^outlook\.com$/, 'Outlook'],
  [/^mail\.google\.com$/, 'Gmail'],
  [/^calendar\.google\.com$/, 'Google Calendar'],
  [/^teams\.(microsoft|live)\.com$/, 'Teams'],
];

// The app's name if the URL is one of those web apps, otherwise null.
export function tabOnlyApp(url) {
  try {
    const host = new URL(url).hostname.replace(/^www\./, '');
    return TAB_ONLY_APPS.find(([re]) => re.test(host))?.[1] ?? null;
  } catch {
    return null;
  }
}

// Open a site that can't be framed in a tab of its own.
export function openInTab(url) {
  window.open(url, '_blank', 'noopener');
}

// Turn share links into their embed players, which work without unblocking and play inline.
export function toEmbed(url) {
  try {
    const u = new URL(url);
    const host = u.hostname.replace(/^www\.|^m\./, '');
    if (host === 'youtube.com' && u.pathname === '/watch' && u.searchParams.get('v')) {
      const list = u.searchParams.get('list');
      return `https://www.youtube.com/embed/${u.searchParams.get('v')}${list ? `?list=${list}` : ''}`;
    }
    if (host === 'youtube.com' && u.pathname === '/playlist' && u.searchParams.get('list')) {
      return `https://www.youtube.com/embed/videoseries?list=${u.searchParams.get('list')}`;
    }
    if (host === 'youtube.com' && u.pathname.startsWith('/shorts/')) return `https://www.youtube.com/embed/${u.pathname.split('/')[2]}`;
    if (host === 'youtu.be') return `https://www.youtube.com/embed/${u.pathname.slice(1)}`;
    const sp = u.pathname.match(/^\/(?:intl-\w+\/)?(track|album|playlist|episode|show|artist)\/(\w+)/);
    if (host === 'open.spotify.com' && sp) return `https://open.spotify.com/embed/${sp[1]}/${sp[2]}`;
    return url;
  } catch {
    return url;
  }
}

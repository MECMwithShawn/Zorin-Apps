// Smart favorites organizer: pure logic, no browser APIs, so it can be tested on its own.
//
// It never decides on its own. buildPlan() proposes where each loose favorite should go, with a reason and a
// confidence; the page shows the plan, the user adjusts it, and only then are favorites moved (and can be moved back).
//
// Where a favorite goes, in order:
//   1. A folder you already have that holds links from the same site ("like 3 other irs.gov links in IRS").
//   2. A category from the site's address (about 300 well-known sites) or from keywords and the kind of address
//      (.gov, local servers, files). If one of your folders already stands for that category (its name, or what's in
//      it), the favorite goes there; otherwise into a new folder named after the category.
//   3. One of your folders whose name appears in the favorite's title or address ("Jeep" → Jeep).
//   4. Otherwise it stays where it is, marked "not sure".

export const CATEGORIES = [
  { id: 'ai', name: 'AI', names: ['ai', 'gpt', 'llm', 'chatbots'],
    domains: ['openai.com', 'chatgpt.com', 'chat.com', 'claude.ai', 'anthropic.com', 'gemini.google.com', 'bard.google.com', 'copilot.microsoft.com', 'perplexity.ai', 'huggingface.co', 'midjourney.com', 'poe.com', 'mistral.ai', 'grok.com', 'x.ai', 'character.ai', 'deepseek.com', 'aistudio.google.com', 'notebooklm.google.com', 'runwayml.com', 'elevenlabs.io', 'replicate.com', 'ollama.com', 'stability.ai', 'leonardo.ai', 'suno.com', 'gamma.app'],
    words: ['chatgpt', 'openai', 'claude', 'gemini', 'copilot', 'llm', 'prompt', 'gpt'] },
  { id: 'mail', name: 'Email & Calendar', names: ['email', 'mail', 'calendar', 'inbox'],
    domains: ['outlook.live.com', 'outlook.office.com', 'outlook.office365.com', 'outlook.com', 'mail.google.com', 'gmail.com', 'calendar.google.com', 'mail.yahoo.com', 'proton.me', 'protonmail.com', 'icloud.com', 'fastmail.com', 'zoho.com'],
    words: ['inbox', 'webmail'] },
  { id: 'video', name: 'Video', names: ['video', 'videos', 'youtube', 'yt', 'tv', 'movies', 'streaming', 'watch'],
    domains: ['youtube.com', 'youtu.be', 'netflix.com', 'hulu.com', 'twitch.tv', 'vimeo.com', 'disneyplus.com', 'primevideo.com', 'max.com', 'hbomax.com', 'paramountplus.com', 'peacocktv.com', 'tubitv.com', 'pluto.tv', 'crunchyroll.com', 'rumble.com', 'dailymotion.com', 'plex.tv', 'tv.apple.com', 'sling.com', 'youtubetv.com'],
    words: ['youtube', 'video', 'trailer', 'episode', 'stream'] },
  { id: 'music', name: 'Music', names: ['music', 'songs', 'chords', 'guitar', 'tabs', 'audio', 'podcasts'],
    domains: ['spotify.com', 'open.spotify.com', 'music.youtube.com', 'music.apple.com', 'soundcloud.com', 'pandora.com', 'tidal.com', 'deezer.com', 'bandcamp.com', 'ultimate-guitar.com', 'tabs.ultimate-guitar.com', 'chordify.net', 'songsterr.com', 'e-chords.com', 'musicnotes.com', 'genius.com', 'last.fm', 'audible.com', 'iheart.com'],
    words: ['chords', 'lyrics', 'guitar', 'tab', 'song', 'album', 'playlist', 'podcast', 'worship', 'capo', 'chord', 'transpose', 'fingerstyle', 'strumming'] },
  { id: 'social', name: 'Social', names: ['social', 'friends', 'community'],
    domains: ['facebook.com', 'x.com', 'twitter.com', 'instagram.com', 'linkedin.com', 'reddit.com', 'tiktok.com', 'discord.com', 'threads.net', 'bsky.app', 'pinterest.com', 'snapchat.com', 'tumblr.com', 'mastodon.social', 'nextdoor.com', 'whatsapp.com', 'web.whatsapp.com', 'telegram.org', 'messenger.com', 'quora.com'],
    words: ['facebook', 'reddit', 'twitter', 'instagram'] },
  { id: 'news', name: 'News', names: ['news', 'reading', 'articles'],
    domains: ['cnn.com', 'bbc.com', 'bbc.co.uk', 'nytimes.com', 'msn.com', 'news.google.com', 'reuters.com', 'apnews.com', 'foxnews.com', 'wsj.com', 'washingtonpost.com', 'npr.org', 'theguardian.com', 'usatoday.com', 'nbcnews.com', 'cbsnews.com', 'abcnews.go.com', 'news.yahoo.com', 'axios.com', 'politico.com', 'bloomberg.com', 'theverge.com', 'arstechnica.com', 'techcrunch.com', 'wired.com', 'engadget.com', 'news.ycombinator.com', 'drudgereport.com', 'newsmax.com', 'thehill.com', 'cnet.com', 'zdnet.com', 'tomshardware.com', 'weather.com', 'accuweather.com'],
    words: ['news', 'headlines', 'breaking'] },
  { id: 'shopping', name: 'Shopping', names: ['shopping', 'shop', 'stores', 'deals', 'buy', 'wishlist'],
    domains: ['amazon.com', 'ebay.com', 'walmart.com', 'target.com', 'bestbuy.com', 'etsy.com', 'costco.com', 'homedepot.com', 'lowes.com', 'newegg.com', 'aliexpress.com', 'temu.com', 'wayfair.com', 'ikea.com', 'samsclub.com', 'kohls.com', 'macys.com', 'nordstrom.com', 'zappos.com', 'chewy.com', 'shein.com', 'microcenter.com', 'bhphotovideo.com', 'slickdeals.net', 'camelcamelcamel.com', 'instacart.com', 'doordash.com', 'ubereats.com', 'harborfreight.com', 'rei.com', 'apple.com/shop'],
    words: ['cart', 'order', 'shop', 'store', 'deal', 'coupon', 'buy'] },
  { id: 'finance', name: 'Finance', names: ['finance', 'money', 'bank', 'banking', 'bills', 'budget', 'credit', 'accounts', 'payments'],
    domains: ['chase.com', 'wellsfargo.com', 'bankofamerica.com', 'capitalone.com', 'citi.com', 'usbank.com', 'discover.com', 'americanexpress.com', 'paypal.com', 'venmo.com', 'zellepay.com', 'creditkarma.com', 'experian.com', 'equifax.com', 'transunion.com', 'mint.intuit.com', 'ynab.com', 'nerdwallet.com', 'sofi.com', 'ally.com', 'navyfederal.org', 'usaa.com', 'synchrony.com', 'affirm.com', 'klarna.com', 'cash.app', 'pnc.com', 'truist.com', 'regions.com', 'tdbank.com', 'chime.com', 'marcus.com'],
    words: ['bank', 'banking', 'credit', 'loan', 'mortgage', 'payment', 'bill', 'bills', 'budget', 'checking', 'savings', 'statement'] },
  { id: 'invest', name: 'Investing', names: ['investing', 'invest', 'stocks', 'stock', 'trading', 'trade', 'markets', 'crypto', 'portfolio', 'futures', 'options'],
    domains: ['fidelity.com', 'schwab.com', 'robinhood.com', 'vanguard.com', 'etrade.com', 'tdameritrade.com', 'webull.com', 'tradingview.com', 'finance.yahoo.com', 'marketwatch.com', 'seekingalpha.com', 'investing.com', 'morningstar.com', 'finviz.com', 'stocktwits.com', 'coinbase.com', 'binance.com', 'kraken.com', 'databento.com', 'tradestation.com', 'interactivebrokers.com', 'ninjatrader.com', 'bookmap.com', 'cmegroup.com', 'barchart.com', 'nasdaq.com', 'nyse.com', 'zacks.com', 'benzinga.com', 'thinkorswim.com', 'tastytrade.com', 'polygon.io', 'unusualwhales.com', 'forexfactory.com', 'investopedia.com', 'tradovate.com', 'topstep.com', 'apextraderfunding.com'],
    words: ['invest', 'investing', 'stock', 'stocks', 'trading', 'trade', 'portfolio', 'crypto', 'bitcoin', 'futures', 'options', 'ticker', 'market', 'markets', 'etf', 'dividend', 'bookmap', 'heatmap', 'liquidity', 'orderflow', 'order flow', 'forex', 'scalping', 'day trading', 'nq', 'es futures'] },
  { id: 'gov', name: 'Government & Taxes', names: ['government', 'gov', 'taxes', 'tax', 'irs', 'dmv', 'benefits', 'legal'],
    domains: ['irs.gov', 'ssa.gov', 'usa.gov', 'va.gov', 'medicare.gov', 'healthcare.gov', 'usps.com', 'login.gov', 'id.me', 'travel.state.gov', 'uscis.gov', 'studentaid.gov', 'treasurydirect.gov', 'texas.gov', 'dmv.org', 'courtlistener.com', 'pacer.gov', 'turbotax.intuit.com', 'myturbotax.intuit.com', 'hrblock.com', 'taxact.com', 'freetaxusa.com', 'taxslayer.com'],
    words: ['tax', 'taxes', 'irs', 'dmv', 'license', 'passport', 'benefits', 'court', 'county', 'city of', 'state of', 'w2', '1099', '1040', 'refund', 'turbotax', 'irs'] },
  { id: 'dev', name: 'Development', names: ['dev', 'development', 'code', 'coding', 'programming', 'github', 'git', 'software', 'engineering', 'docs'],
    domains: ['github.com', 'gitlab.com', 'bitbucket.org', 'stackoverflow.com', 'stackexchange.com', 'npmjs.com', 'pypi.org', 'developer.mozilla.org', 'docs.python.org', 'learn.microsoft.com', 'code.visualstudio.com', 'codepen.io', 'jsfiddle.net', 'replit.com', 'devdocs.io', 'crates.io', 'docs.rs', 'nuget.org', 'hub.docker.com', 'docker.com', 'kubernetes.io', 'regex101.com', 'caniuse.com', 'dev.to', 'hashnode.com', 'leetcode.com', 'hackerrank.com', 'jetbrains.com', 'postman.com', 'json.org', 'readthedocs.io', 'gist.github.com', 'sourceforge.net', 'go.dev', 'rust-lang.org', 'nodejs.org', 'react.dev', 'vuejs.org', 'svelte.dev', 'tailwindcss.com', 'w3.org', 'chromewebstore.google.com', 'partner.microsoft.com', 'developer.chrome.com'],
    words: ['api', 'sdk', 'documentation', 'docs', 'github', 'repo', 'repository', 'code', 'programming', 'javascript', 'python', 'powershell', 'regex', 'npm', 'compiler'] },
  { id: 'cloud', name: 'Cloud & Hosting', names: ['cloud', 'aws', 'azure', 'gcp', 'hosting', 'servers', 'devops', 'infra', 'infrastructure'],
    domains: ['aws.amazon.com', 'console.aws.amazon.com', 'lightsail.aws.amazon.com', 'azure.microsoft.com', 'cloud.google.com', 'console.cloud.google.com', 'cloudflare.com', 'dash.cloudflare.com', 'digitalocean.com', 'cloud.digitalocean.com', 'vercel.com', 'netlify.com', 'heroku.com', 'linode.com', 'vultr.com', 'hetzner.com', 'render.com', 'fly.io', 'supabase.com', 'firebase.google.com', 'godaddy.com', 'namecheap.com', 'porkbun.com', 'squarespace.com', 'wix.com', 'wordpress.com', 'macincloud.com', 'tailscale.com', 'ngrok.com', 'terraform.io'],
    words: ['aws', 'azure', 'cloud', 'server', 'hosting', 'dns', 'domain', 'ec2', 's3', 'lambda', 'vm', 'lightsail'] },
  { id: 'itadmin', name: 'IT admin', names: ['it admin', 'work admin', 'it', 'admin', 'sysadmin', 'endpoint', 'intune', 'sccm', 'mecm', 'configmgr', 'msft admin', 'work tools'],
    domains: ['intune.microsoft.com', 'endpoint.microsoft.com', 'entra.microsoft.com', 'admin.microsoft.com', 'portal.azure.com', 'aad.portal.azure.com', 'security.microsoft.com', 'compliance.microsoft.com', 'purview.microsoft.com', 'admin.exchange.microsoft.com', 'admin.teams.microsoft.com', 'admin.powerplatform.microsoft.com', 'myapps.microsoft.com', 'myaccount.microsoft.com', 'techcommunity.microsoft.com', 'learn.microsoft.com/en-us/mem', 'learn.microsoft.com/en-us/intune', 'learn.microsoft.com/en-us/entra', 'learn.microsoft.com/en-us/powershell', 'patchmypc.com', 'systemcenterdudes.com', 'prajwaldesai.com', 'anoopcnair.com', 'recastsoftware.com', 'manageengine.com', 'pdq.com', 'ninjaone.com', 'servicenow.com', 'service-now.com', 'okta.com', 'jamf.com'],
    words: ['intune', 'sccm', 'mecm', 'configmgr', 'autopilot', 'entra', 'active directory', 'gpo', 'group policy', 'sysadmin', 'endpoint', 'wsus', 'defender', 'compliance', 'm365', 'exchange admin', 'azure ad', 'tenant', 'helpdesk', 'ticket', 'servicenow'] },
  { id: 'work', name: 'Productivity', names: ['work', 'office', 'productivity', 'tools', 'docs', 'documents', 'files', 'drive', 'notes'],
    domains: ['office.com', 'microsoft365.com', 'onedrive.live.com', 'sharepoint.com', 'teams.microsoft.com', 'teams.live.com', 'docs.google.com', 'drive.google.com', 'sheets.google.com', 'slides.google.com', 'notion.so', 'trello.com', 'asana.com', 'monday.com', 'slack.com', 'zoom.us', 'dropbox.com', 'box.com', 'evernote.com', 'onenote.com', 'todoist.com', 'canva.com', 'figma.com', 'miro.com', 'airtable.com', 'clickup.com', 'atlassian.net', 'jira.com', 'confluence.com', 'calendly.com', 'docusign.com', 'adobe.com', 'ilovepdf.com', 'smallpdf.com', 'grammarly.com', 'deepl.com', 'translate.google.com', 'lastpass.com', '1password.com', 'bitwarden.com', 'keepass.info'],
    words: ['spreadsheet', 'document', 'meeting', 'notes', 'tasks', 'project', 'password'] },
  { id: 'jobs', name: 'Jobs & Career', names: ['jobs', 'job', 'career', 'careers', 'hiring', 'resume', 'interview', 'work search'],
    domains: ['indeed.com', 'glassdoor.com', 'ziprecruiter.com', 'monster.com', 'dice.com', 'usajobs.gov', 'careerbuilder.com', 'wellfound.com', 'angel.co', 'myworkdayjobs.com', 'workday.com', 'lever.co', 'greenhouse.io', 'icims.com', 'simplyhired.com', 'flexjobs.com', 'upwork.com', 'fiverr.com', 'levels.fyi', 'teal.com', 'jobright.ai', 'otta.com', 'builtin.com', 'hired.com', 'robertHalf.com', 'roberthalf.com', 'teksystems.com', 'kforce.com', 'insightglobal.com'],
    words: ['job', 'jobs', 'career', 'careers', 'hiring', 'apply', 'application', 'resume', 'interview', 'recruiter', 'salary', 'position', 'opening', 'cv', 'cover letter', 'linkedin'] },
  { id: 'learn', name: 'Learning', names: ['learn', 'learning', 'training', 'courses', 'education', 'school', 'study', 'certification', 'certs', 'tutorials'],
    domains: ['coursera.org', 'udemy.com', 'khanacademy.org', 'edx.org', 'pluralsight.com', 'linkedin.com/learning', 'skillshare.com', 'codecademy.com', 'freecodecamp.org', 'w3schools.com', 'duolingo.com', 'brilliant.org', 'udacity.com', 'cbtnuggets.com', 'itpro.tv', 'acloudguru.com', 'tryhackme.com', 'hackthebox.com', 'comptia.org', 'examtopics.com', 'credly.com', 'quizlet.com', 'chegg.com', 'ted.com', 'masterclass.com', 'blackboard.com', 'canvas.instructure.com'],
    words: ['course', 'courses', 'training', 'tutorial', 'lesson', 'lessons', 'certification', 'exam', 'lecture', 'study guide', 'practice test'] },
  { id: 'faith', name: 'Faith', names: ['faith', 'bible', 'church', 'devotional', 'christian', 'prayer', 'sermons', 'ministry'],
    domains: ['godlovesyousmile.org', 'biblegateway.com', 'bible.com', 'youversion.com', 'esv.org', 'blueletterbible.org', 'biblehub.com', 'gotquestions.org', 'desiringgod.org', 'ligonier.org', 'thegospelcoalition.org', 'openbible.info', 'crosswalk.com', 'biblestudytools.com', 'logos.com', 'rightnowmedia.org', 'churchofjesuschrist.org', 'die-bibel.de', 'bibleserver.com', 'biblia.com', 'bibliatodo.com', 'bibelserver.com'],
    words: ['bible', 'church', 'scripture', 'sermon', 'devotional', 'prayer', 'gospel', 'jesus', 'christ', 'faith', 'worship', 'ministry', 'verse', 'fellowship', 'bibel', 'biblia', 'iglesia', 'kirche', 'psalm', 'sermons'] },
  { id: 'travel', name: 'Travel & Maps', names: ['travel', 'trips', 'vacation', 'maps', 'flights', 'hotels'],
    domains: ['maps.google.com', 'google.com/maps', 'bing.com/maps', 'airbnb.com', 'booking.com', 'expedia.com', 'kayak.com', 'hotels.com', 'tripadvisor.com', 'delta.com', 'united.com', 'aa.com', 'southwest.com', 'jetblue.com', 'alaskaair.com', 'marriott.com', 'hilton.com', 'ihg.com', 'hyatt.com', 'vrbo.com', 'uber.com', 'lyft.com', 'amtrak.com', 'flightaware.com', 'google.com/travel', 'priceline.com', 'hertz.com', 'enterprise.com', 'nps.gov', 'recreation.gov'],
    words: ['flight', 'flights', 'hotel', 'trip', 'travel', 'vacation', 'map', 'maps', 'directions', 'airline', 'reservation'] },
  { id: 'auto', name: 'Cars', names: ['cars', 'car', 'auto', 'automotive', 'truck', 'vehicle', 'jeep', 'garage'],
    domains: ['jeep.com', 'mopar.com', 'ford.com', 'chevrolet.com', 'gm.com', 'toyota.com', 'honda.com', 'tesla.com', 'ram.com', 'dodge.com', 'autotrader.com', 'cars.com', 'carfax.com', 'carmax.com', 'carvana.com', 'kbb.com', 'edmunds.com', 'autozone.com', 'oreillyauto.com', 'advanceautoparts.com', 'rockauto.com', 'quadratec.com', 'extremeterrain.com', 'jlwranglerforums.com', 'wranglerforum.com', 'nhtsa.gov', 'fueleconomy.gov', 'gasbuddy.com', 'progressive.com', 'geico.com', 'statefarm.com', 'allstate.com'],
    words: ['jeep', 'wrangler', 'gladiator', 'truck', 'car', 'cars', 'vehicle', 'tire', 'tires', 'parts', 'mod', 'lift kit', 'dealer', 'vin', 'recall', 'mpg'] },
  { id: 'food', name: 'Food & Recipes', names: ['food', 'recipes', 'recipe', 'cooking', 'meals', 'restaurants', 'kitchen'],
    domains: ['allrecipes.com', 'foodnetwork.com', 'seriouseats.com', 'cooking.nytimes.com', 'bonappetit.com', 'epicurious.com', 'tasty.co', 'budgetbytes.com', 'delish.com', 'simplyrecipes.com', 'thekitchn.com', 'kingarthurbaking.com', 'yelp.com', 'opentable.com', 'tasteofhome.com', 'bbcgoodfood.com', 'food.com', 'pinchofyum.com'],
    words: ['recipe', 'recipes', 'cooking', 'bake', 'baking', 'dinner', 'meal', 'restaurant', 'menu', 'kitchen'] },
  { id: 'games', name: 'Games', names: ['games', 'gaming', 'game', 'play'],
    domains: ['store.steampowered.com', 'steamcommunity.com', 'steampowered.com', 'epicgames.com', 'xbox.com', 'playstation.com', 'nintendo.com', 'itch.io', 'gog.com', 'ign.com', 'gamespot.com', 'polygon.com', 'kotaku.com', 'chess.com', 'lichess.org', 'roblox.com', 'minecraft.net', 'ea.com', 'blizzard.com', 'battle.net', 'riotgames.com', 'sega.com', 'square-enix.com', 'nexusmods.com', 'ign.com', 'fandom.com', 'speedrun.com', 'humblebundle.com'],
    words: ['game', 'games', 'gaming', 'steam', 'xbox', 'playstation', 'nintendo', 'mod', 'mods', 'walkthrough', 'online'] },
  { id: 'health', name: 'Health', names: ['health', 'medical', 'doctor', 'fitness', 'wellness', 'insurance'],
    domains: ['mychart.com', 'webmd.com', 'mayoclinic.org', 'clevelandclinic.org', 'nih.gov', 'cdc.gov', 'goodrx.com', 'cvs.com', 'walgreens.com', 'zocdoc.com', 'myfitnesspal.com', 'strava.com', 'fitbit.com', 'peloton.com', 'teladoc.com', 'bcbs.com', 'uhc.com', 'aetna.com', 'cigna.com', 'humana.com', 'kp.org', 'healthline.com', 'medlineplus.gov'],
    words: ['health', 'doctor', 'medical', 'pharmacy', 'prescription', 'clinic', 'hospital', 'fitness', 'workout', 'diet', 'insurance', 'patient', 'appointment'] },
  { id: 'home', name: 'Home lab & local', names: ['home lab', 'homelab', 'local', 'lan', 'network', 'nas', 'servers', 'self-hosted', 'selfhosted', 'router'],
    domains: [],
    words: ['router', 'nas', 'pihole', 'pi-hole', 'proxmox', 'truenas', 'unifi', 'homeassistant', 'home assistant', 'plex', 'jellyfin', 'synology', 'portainer', 'grafana', 'homelab', 'raspberry', 'raspberry pi', 'self hosted', 'selfhosted', 'nas', 'docker'] },
];

const BY_ID = new Map(CATEGORIES.map((c) => [c.id, c]));
// Kinds close enough that a shared site wins (YouTube Music belongs with your YouTube folder).
const KIN = { video: 'media', music: 'media' };
export const categoryById = (id) => BY_ID.get(id);

// Public suffixes that take two labels (enough for the sites people bookmark; not the full PSL).
const TWO_LEVEL = new Set(['co.uk', 'org.uk', 'ac.uk', 'gov.uk', 'com.au', 'net.au', 'org.au', 'co.nz', 'co.jp', 'co.in', 'com.br', 'com.mx', 'co.za', 'com.tr', 'com.cn', 'com.sg', 'co.kr']);

export function hostOf(url) {
  try {
    const u = new URL(url);
    return u.hostname.toLowerCase().replace(/^www\d?\./, '');
  } catch {
    return '';
  }
}

// "mail.google.com" → "google.com"; "bbc.co.uk" → "bbc.co.uk"; IPs and single labels unchanged.
export function siteOf(host) {
  if (!host || /^\d+\.\d+\.\d+\.\d+$/.test(host) || !host.includes('.')) return host;
  const parts = host.split('.');
  const last2 = parts.slice(-2).join('.');
  return TWO_LEVEL.has(last2) && parts.length >= 3 ? parts.slice(-3).join('.') : last2;
}

const STOP = new Set(['the', 'and', 'for', 'with', 'your', 'you', 'from', 'that', 'this', 'are', 'www', 'com', 'net', 'org', 'http', 'https', 'html', 'htm', 'php', 'aspx', 'index', 'home', 'page', 'login', 'sign', 'signin', 'official', 'site', 'welcome', 'online', 'free', 'new', 'how', 'what', 'all', 'app', 'web']);

export function words(text) {
  return (text || '').toLowerCase().normalize('NFKD').replace(/[̀-ͯ]/g, '')
    .split(/[^a-z0-9]+/).filter((w) => w.length >= 2 && !STOP.has(w));
}

// Local or private addresses, and files on disk, belong to the home lab.
// Devices on your network (router, NAS, home server). Files on disk are judged by their names instead.
export function isLocal(url) {
  if (/^file:/i.test(url)) return false;
  const h = hostOf(url);
  return h.endsWith('.local') || h.endsWith('.lan') || h.endsWith('.home') || h.endsWith('.internal') || h.endsWith('.hole')
    || /^10\./.test(h) || /^192\.168\./.test(h) || /^172\.(1[6-9]|2\d|3[01])\./.test(h);
}
// This computer (dev servers come and go): a home-lab guess, but not a confident one.
const isLoopback = (url) => /^(localhost|127\.\d+\.\d+\.\d+|\[::1\])$/.test(hostOf(url));
const isSearchPage = (url) => /^(www\.)?(google\.[a-z.]+|bing\.com|duckduckgo\.com|search\.yahoo\.com|search\.brave\.com)$/.test(hostOf(url))
  && /\/search|[?&]q=/.test(url);
// Sites whose pages are about anything: judge those by the page's title (and path) before the site itself.
const PLATFORMS = new Set(['youtube.com', 'm.youtube.com', 'youtu.be', 'reddit.com', 'old.reddit.com', 'docs.google.com', 'drive.google.com',
  'sheets.google.com', 'amazon.com', 'smile.amazon.com', 'ebay.com', 'walmart.com', 'etsy.com', 'x.com', 'twitter.com', 'facebook.com',
  'medium.com', 'pinterest.com', 'google.com', 'bing.com', 'quora.com', 'substack.com']);
// Platform names in page titles ("… - Google Docs", "Amazon.com: …") say nothing about what the page is about.
const PLATFORM_WORDS = new Set(['google', 'docs', 'sheets', 'slides', 'drive', 'forms', 'youtube', 'reddit', 'amazon', 'com', 'ebay', 'walmart', 'etsy', 'maps', 'search', 'bing', 'medium', 'pinterest', 'quora', 'substack', 'facebook', 'twitter', 'watch', 'video', 'videos', 'live', 'channel', 'r']);
// Giant multi-product sites: sharing only the parent site (www.microsoft.com vs learn.microsoft.com) means nothing.
const MEGA_SITES = new Set(['microsoft.com', 'google.com', 'amazon.com', 'apple.com', 'yahoo.com', 'live.com', 'office.com', 'adobe.com', 'github.io', 'blogspot.com', 'wordpress.com', 'sharepoint.com', 'azurewebsites.net', 'herokuapp.com', 'netlify.app', 'vercel.app', 'pages.dev']);
const fileName = (url) => { try { return decodeURIComponent(new URL(url).pathname.split('/').pop() || ''); } catch { return ''; } };
// Catch-all folders hold anything; they are never suggested as a destination (you can still sort what's in them).
export const CATCH_ALL = /^(imported( from .*)?|misc\.?|miscellaneous|other|others|unsorted|unfiled|temp|tmp|new folder( \(\d+\))?|bookmarks|favorites|stuff|random|to sort|sort later|read later|later|inbox)$/i;

// The category a site belongs to by its address alone (exact host, then the site, then path-qualified entries).
function categoryByDomain(url) {
  const host = hostOf(url);
  if (!host) return null;
  const site = siteOf(host);
  let path = '';
  try { path = new URL(url).pathname.toLowerCase(); } catch { /* ignore */ }
  let best = null;
  for (const c of CATEGORIES) {
    for (const d of c.domains) {
      const [dHost, dPath] = d.includes('/') ? [d.slice(0, d.indexOf('/')), d.slice(d.indexOf('/'))] : [d, ''];
      if (dPath && !(host === dHost && path.startsWith(dPath))) continue;
      // A more specific match (host or path) beats a site-level one: aws.amazon.com is Cloud, amazon.com is Shopping.
      const score = host === dHost ? 3 + (dPath ? 1 : 0) : host.endsWith(`.${dHost}`) ? 2 : site === dHost ? 1 : 0;
      if (score && (!best || score > best.score || (score === best.score && d.length > best.matched.length))) best = { cat: c, score, matched: dPath ? `${dHost}${dPath}` : dHost };
    }
  }
  return best;
}

function categoryByWords(bm, { contentOnly = false } = {}) {
  if (!contentOnly && isLocal(bm.url)) return { cat: BY_ID.get('home'), why: 'a device on your network' };
  const host = hostOf(bm.url);
  if (!contentOnly && (host.endsWith('.gov') || host.endsWith('.mil') || /\.gov\.[a-z]{2}$/.test(host))) return { cat: BY_ID.get('gov'), why: 'a government site' };
  let path = '';
  try { path = new URL(bm.url).pathname; } catch { /* ignore */ }
  const file = /^file:/i.test(bm.url) ? fileName(bm.url) : '';
  const fromUrl = contentOnly ? (/reddit\.com$/.test(host) ? path : '') : file || host.split('.').slice(0, -1).join(' ');
  const ws = new Set([...words(bm.title), ...words(fromUrl)].filter((w) => !contentOnly || !PLATFORM_WORDS.has(w)));
  const title = ` ${(bm.title || '').toLowerCase()} ${file.toLowerCase().replace(/[_.-]+/g, ' ')} `;
  let best = null;
  for (const c of CATEGORIES) {
    const hits = c.words.filter((w) => (w.includes(' ') ? title.includes(` ${w} `) : ws.has(w)));
    if (hits.length && (!best || hits.length > best.hits.length)) best = { cat: c, hits };
  }
  return best ? { cat: best.cat, why: `“${best.hits[0]}” in its name` } : null;
}

// ---------- Learning from your folders ----------

// folders: [{ id, title, path, items: [{ url, title }] }] — your existing folders and what's in them.
export function learnFolders(folders) {
  return folders.map((f) => {
    const sites = new Map();
    const hosts = new Map();
    const cats = new Map();
    for (const it of f.items) {
      const hst = hostOf(it.url);
      const s = siteOf(hst);
      if (hst) hosts.set(hst, (hosts.get(hst) || 0) + 1);
      if (s) sites.set(s, (sites.get(s) || 0) + 1);
      const c = categoryByDomain(it.url)?.cat || categoryByWords(it)?.cat;
      if (c) cats.set(c.id, (cats.get(c.id) || 0) + 1);
    }
    const nameWords = words(f.title);
    const name = f.title.trim().toLowerCase();
    // The category a folder stands for: by its name ("YT" → Video, "IRS" → Government), else by what's mostly in it.
    let category = CATEGORIES.find((c) => c.names.includes(name) || c.id === name)?.id
      || CATEGORIES.find((c) => nameWords.some((w) => c.names.includes(w)))?.id || null;
    if (!category && f.items.length >= 3) {
      const [top, n] = [...cats.entries()].sort((a, b) => b[1] - a[1])[0] || [];
      if (top && n / f.items.length >= 0.6) category = top;
    }
    return { ...f, sites, hosts, category, nameWords, size: f.items.length };
  });
}

// ---------- Classifying one favorite ----------

// Returns { kind: 'folder', folderId, label } | { kind: 'new', categoryId, label } | null, plus why and confidence (0-1).
export function classify(bm, learned, { fromFolderId } = {}) {
  const site = siteOf(hostOf(bm.url));
  const candidates = learned.filter((f) => f.id !== fromFolderId && !CATCH_ALL.test(f.title.trim()));
  // Your folder for a category: the one whose name says it best ("Learn" before "Training"), then the biggest.
  const folderFor = (catId) => {
    const names = categoryById(catId)?.names ?? [];
    const rank = (f) => { const i = names.indexOf(f.title.trim().toLowerCase()); return i < 0 ? 99 : i; };
    return candidates.filter((f) => f.category === catId).sort((a, b) => rank(a) - rank(b) || b.size - a.size)[0];
  };
  const toCategory = (cat, why, confidence) => {
    const yours = folderFor(cat.id);
    return yours ? { kind: 'folder', folderId: yours.id, label: yours.title, confidence, why: `${why}, like “${yours.title}”` }
      : { kind: 'new', categoryId: cat.id, label: cat.name, confidence, why };
  };
  const namedFolder = () => {
    const ws = new Set([...words(bm.title), ...words(bm.url)]);
    return candidates.filter((f) => f.nameWords.length && f.nameWords.every((w) => ws.has(w)) && f.nameWords.join('').length >= 3)
      .sort((a, b) => b.nameWords.length - a.nameWords.length)[0];
  };

  // Search results and this computer's own servers: only a tentative guess (not ticked).
  if (isSearchPage(bm.url)) {
    const w = categoryByWords(bm, { contentOnly: true });
    return w ? { ...toCategory(w.cat, `a search about ${w.why.replace(/ in its name$/, '')}`, 0.4) } : null;
  }
  if (isLoopback(bm.url)) return { ...toCategory(BY_ID.get('home'), 'a server on this computer', 0.45) };

  // Pages on big platforms (a YouTube video, a Google Doc, an Amazon product) and files on disk: what the page or
  // file is about comes first.
  if (PLATFORMS.has(hostOf(bm.url)) || PLATFORMS.has(site) || /^file:/i.test(bm.url)) {
    const named = namedFolder();
    if (named) return { kind: 'folder', folderId: named.id, label: named.title, confidence: 0.7, why: `“${named.title}” is in its name` };
    const w = categoryByWords(bm, { contentOnly: true });
    if (w) return toCategory(w.cat, w.why, 0.65);
  }

  // 1. A folder that already has links from this site. The exact host (lightsail.aws.amazon.com) is a strong match;
  //    sharing only the parent site (amazon.com) counts when the kinds agree, so shopping links don't join AWS.
  const host = hostOf(bm.url);
  const ownCat = categoryByDomain(bm.url)?.cat.id ?? null;
  if (site) {
    const scored = candidates.map((f) => {
      const sameHost = f.hosts.get(host) || 0;
      const sameSite = f.sites.get(site) || 0;
      const agrees = !ownCat || !f.category || f.category === ownCat || (KIN[ownCat] && KIN[ownCat] === KIN[f.category]);
      return { f, n: sameHost || (agrees && !MEGA_SITES.has(site) ? sameSite : 0), exact: sameHost > 0 };
    }).filter((x) => x.n > 0).sort((a, b) => b.exact - a.exact || b.n - a.n || a.f.size - b.f.size);
    if (scored.length) {
      const { f, n, exact } = scored[0];
      const what = exact ? host : site;
      return { kind: 'folder', folderId: f.id, label: f.title, confidence: Math.min(0.95, (exact ? 0.75 : 0.65) + n * 0.08),
        why: `like ${n === 1 ? 'another' : n} ${what} link${n === 1 ? '' : 's'} in “${f.title}”` };
    }
  }

  // 2. A category from the address or keywords; your folder for it if you have one.
  const byDomain = categoryByDomain(bm.url);
  const byWords = byDomain ? null : categoryByWords(bm);
  const hit = byDomain ? { cat: byDomain.cat, why: `${byDomain.matched} is ${byDomain.cat.name}`, confidence: 0.85 }
    : byWords ? { cat: byWords.cat, why: `${byWords.why}`, confidence: 0.6 } : null;
  if (hit) return toCategory(hit.cat, hit.why, hit.confidence);

  // 3. A folder whose name appears in the favorite's title or address.
  const named = namedFolder();
  if (named) return { kind: 'folder', folderId: named.id, label: named.title, confidence: 0.55, why: `“${named.title}” is in its name` };

  return null;
}

// ---------- Duplicates ----------

export const DUP_FOLDER = 'Duplicates to review';

// The same page, conservatively: a missed duplicate does no harm, a false match would move a real favorite aside.
// Only http(s) addresses are compared; the port, path case and #fragment all count; only tracking parameters
// (utm_*, fbclid, gclid, mc_cid, mc_eid), "www." and a trailing slash are ignored.
export function normalizeUrl(url) {
  const raw = (url || '').trim();
  let u;
  try { u = new URL(raw); } catch { return raw; }
  if (!/^https?:$/.test(u.protocol)) return raw;
  for (const k of [...u.searchParams.keys()]) if (/^(utm_.+|fbclid|gclid|mc_cid|mc_eid)$/i.test(k)) u.searchParams.delete(k);
  const q = u.searchParams.toString();
  const hash = u.hash.length > 1 ? u.hash : '';
  return `${u.host.replace(/^www\./, '')}${u.pathname.replace(/\/+$/, '')}${q ? `?${q}` : ''}${hash}`;
}

// Groups of copies of the same page: { keep, extras }. Copies already in the duplicates folder don't count.
// The copy kept is one already filed in a folder when there is one, so the loose copy is the one set aside.
export function findDuplicates(bookmarks) {
  const groups = new Map();
  for (const b of bookmarks) {
    if (!b.url || b.inDup) continue;
    const k = normalizeUrl(b.url);
    if (!groups.has(k)) groups.set(k, []);
    groups.get(k).push(b);
  }
  return [...groups.values()].filter((g) => g.length > 1).map((g) => {
    const keep = g.find((b) => b.path.length > 1) ?? g[0];
    return { keep, extras: g.filter((b) => b !== keep) };
  });
}

// ---------- The plan ----------

// The favorites bar, Other favorites and Mobile favorites; never managed (policy) or Workspace folders.
export function rootsOf(tree) {
  const top = (tree[0]?.children ?? []).filter((n) => !n.unmodifiable && n.folderType !== 'managed' && !/workspace/i.test(n.title || ''));
  const find = (type, id, i) => top.find((n) => n.folderType === type) ?? top.find((n) => n.id === id) ?? top[i];
  const bar = find('bookmarks-bar', '1', 0);
  const other = find('other', '2', 1);
  const mobile = top.find((n) => n.folderType === 'mobile' || n.id === '3');
  return { bar, other, all: [bar, other, mobile].filter((n, i, a) => n && a.indexOf(n) === i) };
}

// tree: chrome.bookmarks.getTree(). sortFolders: ids of folders whose contents should be sorted too ("Imported").
// Returns { items: [{ id, title, url, fromId, fromTitle, index, target|null }], folders, newCategories, duplicates }
export function buildPlan(tree, { sortFolders = [] } = {}) {
  const { bar, other, all: roots } = rootsOf(tree);
  const folders = [];
  const all = [];
  const walk = (node, path, inDup) => {
    for (const ch of node.children ?? []) {
      if (ch.unmodifiable) continue;
      if (ch.url) { all.push({ ...ch, parentTitle: node.title, path, inDup }); continue; }
      const dup = inDup || ch.title === DUP_FOLDER;
      if (!dup) {
        folders.push({ id: ch.id, title: ch.title, path: [...path, ch.title].join(' › '), parentId: node.id,
          items: (ch.children ?? []).filter((x) => x.url && !x.unmodifiable) });
      }
      walk(ch, [...path, ch.title], dup);
    }
  };
  for (const root of roots) walk(root, [root.title], false);
  const learned = learnFolders(folders);
  const loose = [bar, other].filter(Boolean).flatMap((r) => (r.children ?? []).filter((x) => x.url && !x.unmodifiable)
    .map((x) => ({ ...x, fromId: r.id, fromTitle: r.title })));
  const extra = folders.filter((f) => sortFolders.includes(f.id))
    .flatMap((f) => f.items.map((x) => ({ ...x, fromId: f.id, fromTitle: f.title })));
  const items = [...loose, ...extra].map((bm) => ({
    id: bm.id, title: bm.title, url: bm.url, fromId: bm.fromId, fromTitle: bm.fromTitle, index: bm.index,
    target: classify(bm, learned, { fromFolderId: bm.fromId }),
  }));
  const newCategories = [...new Set(items.filter((i) => i.target?.kind === 'new').map((i) => i.target.categoryId))];
  return {
    items, newCategories, duplicates: findDuplicates(all), barId: bar?.id, otherId: other?.id,
    folders: learned.map(({ id, title, path, size, category }) => ({ id, title, path, size, category })),
  };
}

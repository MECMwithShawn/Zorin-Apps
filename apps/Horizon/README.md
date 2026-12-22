# Axentra Horizon

A new tab page for **Brave**, the browser that comes with Zorin OS. No account and no tracking.

- **Photos** that change with the time of day, or your own pictures
- **Clock, weather and world clocks**
- **To-dos, notes, habits and reminders**, plus a calendar that can follow Google or Outlook calendar links
- **News headlines, a focus timer, calm sounds and a music player**
- **Tab stash**: put a window's tabs away and bring them back later

## Install

Pick **Horizon** in Axentra Command, then close Brave completely and open it again. If Brave asks, turn Horizon on and keep it as your new tab page.

## What it can access

Brave says Horizon can **read and change your data on all websites**. It needs that for the optional bookmarks bar on websites (off until you turn it on), the Board, and the calendar and news feeds. It can also see your bookmarks, open tabs and most visited sites.

What you type stays in your browser. Settings, reminders and habits follow you if you use Brave Sync.

It connects to Bing for photos, Open-Meteo and BigDataCloud for weather and place names, and the news sites in the headlines card (BBC, NPR, The New York Times, The Guardian and Al Jazeera to start with). It also connects to any calendars you add and to YouTube or Spotify if you use the music player.

Weather uses your location. If you don't share it, Horizon asks get.geojs.io for an approximate one from your internet address. To avoid both, set a city in **Settings → General**. You can turn off any card in **Settings → Appearance**.

## Good to know

- Google Chrome is set up the same way but hasn't been tested. Firefox isn't supported.
- Brave doesn't let extensions save to a folder by themselves, so make backups with **Settings → Backup → Export**.

## Remove it

```bash
sudo apt remove axentra-horizon
```

Then restart Brave.

## Build it

See the top of `packaging/package.py`. Calendar parsing uses [ical.js](https://github.com/kewisch/ical.js) (MPL-2.0, licence in `js/vendor`).

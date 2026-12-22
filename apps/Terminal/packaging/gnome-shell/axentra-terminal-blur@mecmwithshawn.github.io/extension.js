// Axentra Terminal acrylic: a background-blur actor under each Axentra Terminal window, so the
// translucent parts of the window show the desktop blurred, as Windows' acrylic does.
//
// The terminal writes {"blur": bool, "radius": px} to ~/.config/axentra-terminal/compositor.json
// whenever the active pane's acrylic setting changes; this extension follows that file.
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const WM_CLASSES = new Set(['Axentra-terminal', 'axentra-terminal', 'AxentraTerminal']);

export default class AxentraTerminalAcrylic extends Extension {
    enable() {
        this._config = {blur: false, radius: 32};
        this._tracked = new Map();
        this._file = Gio.File.new_for_path(GLib.build_filenamev([GLib.get_user_config_dir(), 'axentra-terminal', 'compositor.json']));
        this._readConfig();
        try {
            this._monitor = this._file.monitor_file(Gio.FileMonitorFlags.WATCH_MOVES, null);
            this._monitorId = this._monitor.connect('changed', () => {
                this._readConfig();
                this._applyAll();
            });
        } catch (e) {
            logError(e, 'Axentra Terminal acrylic: cannot watch compositor.json');
        }
        this._createdId = global.display.connect('window-created', (_d, win) => this._consider(win));
        for (const actor of global.get_window_actors())
            this._consider(actor.meta_window);
    }

    disable() {
        if (this._createdId)
            global.display.disconnect(this._createdId);
        this._createdId = 0;
        if (this._monitor) {
            this._monitor.disconnect(this._monitorId);
            this._monitor.cancel();
        }
        this._monitor = null;
        for (const win of [...this._tracked.keys()])
            this._untrack(win);
        this._tracked = null;
    }

    _readConfig() {
        try {
            const [ok, bytes] = this._file.load_contents(null);
            if (!ok)
                return;
            const cfg = JSON.parse(new TextDecoder().decode(bytes));
            this._config = {
                blur: !!cfg.blur,
                radius: Math.max(4, Math.min(120, Number(cfg.radius) || 32)),
            };
        } catch {
            this._config = {blur: false, radius: 32};
        }
    }

    _consider(win) {
        if (!win || this._tracked.has(win))
            return;
        // The class can arrive after the window is created.
        if (!WM_CLASSES.has(win.get_wm_class())) {
            if (!win._axtClassId) {
                win._axtClassId = win.connect('notify::wm-class', () => {
                    win.disconnect(win._axtClassId);
                    win._axtClassId = 0;
                    this._consider(win);
                });
            }
            return;
        }
        const actor = win.get_compositor_private();
        if (!actor) {
            // Not mapped yet: wait for the first frame.
            const id = win.connect('shown', () => {
                win.disconnect(id);
                this._consider(win);
            });
            return;
        }
        const effect = new Shell.BlurEffect({mode: Shell.BlurMode.BACKGROUND, radius: this._config.radius, brightness: 1.0});
        const blur = new Clutter.Actor({name: 'axentra-terminal-acrylic', reactive: false});
        blur.add_effect_with_name('blur', effect);
        actor.insert_child_below(blur, null);
        const entry = {actor, blur, effect, ids: []};
        entry.ids.push([win, win.connect('size-changed', () => this._layout(win, entry))]);
        entry.ids.push([actor, actor.connect('notify::width', () => this._layout(win, entry))]);
        entry.ids.push([actor, actor.connect('notify::height', () => this._layout(win, entry))]);
        entry.ids.push([actor, actor.connect('destroy', () => this._untrack(win))]);
        this._tracked.set(win, entry);
        this._layout(win, entry);
        this._apply(entry);
        if (GLib.getenv('AXENTRA_ACRYLIC_DEBUG'))
            console.log(`axentra-acrylic: tracking ${win.get_wm_class()} blur=${this._config.blur} radius=${this._config.radius} size=${entry.blur.width}x${entry.blur.height}`);
    }

    _layout(win, entry) {
        const frame = win.get_frame_rect();
        const buffer = win.get_buffer_rect();
        entry.blur.set_position(frame.x - buffer.x, frame.y - buffer.y);
        entry.blur.set_size(frame.width, frame.height);
        if (GLib.getenv('AXENTRA_ACRYLIC_DEBUG'))
            console.log(`axentra-acrylic: layout ${frame.width}x${frame.height} at ${frame.x - buffer.x},${frame.y - buffer.y}`);
    }

    _apply(entry) {
        entry.blur.visible = this._config.blur;
        entry.effect.radius = this._config.radius;
    }

    _applyAll() {
        for (const entry of this._tracked.values())
            this._apply(entry);
        if (GLib.getenv('AXENTRA_ACRYLIC_DEBUG'))
            console.log(`axentra-acrylic: config blur=${this._config.blur} radius=${this._config.radius} windows=${this._tracked.size}`);
    }

    _untrack(win) {
        const entry = this._tracked?.get(win);
        if (!entry)
            return;
        this._tracked.delete(win);
        for (const [obj, id] of entry.ids) {
            try {
                obj.disconnect(id);
            } catch {}
        }
        if (entry.blur.get_parent())
            entry.blur.destroy();
    }
}

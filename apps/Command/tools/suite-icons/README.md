# Axentra Glass + Precision icons

The approved family uses dark glass tiles, sharp geometric symbols, individual product accents,
and restrained glow. Ghost retains its violet-to-cyan silhouette. Command's hexagonal core connects
six app-colored tiles. PDF document icons are separate and must not be replaced by the app icon.

The source of truth is `src/suite.rs`: a deterministic, resolution-independent Rust renderer.
Small exports simplify facets, dots and the Command core for legibility.

From this directory, regenerate and synchronize the sibling projects:

```powershell
cargo run --release -- out
python sync-assets.py
```

The sync script needs Pillow and the sibling app folders. It copies the same renderer to Ghost
and exports PNG/ICO assets to Vault, CrystalWire, Horizon, AxentraPDF and Spaces. Command uses
the renderer directly for its own icon and cards. Rebuild desktop applications after syncing.
Horizon is loaded unpacked and needs Reload in the browser extensions page.

PDF files keep `pdf-file-glossy.ico`; installers default to glass on fresh installations and
preserve previously saved choices on upgrades. The sync script never touches document icons.

Horizon and CrystalWire now have approved SVG masters and product-local `tools/make-icon.cjs` generators. Command embeds their outline SVGs from `assets/`; the legacy sync script preserves their generated PNG/ICO assets.

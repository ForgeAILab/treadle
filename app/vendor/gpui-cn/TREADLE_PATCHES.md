# Treadle terminal image patch

Base: crates.io `gpui-cn` 0.8.0, upstream
<https://github.com/prabirshrestha/gpui-cn>. The distribution's Apache-2.0
license, Muxy notice, source attribution and tests are retained.

The `ghostty` feature enables Ghostty's PNG decoder and an `image` dependency
for constructing GPUI textures. `terminal/images.rs` copies Ghostty image
pixels into BGRA textures on the engine thread. The cache uses image ID and
Ghostty's generation stamp, so replacing an image with identical dimensions
still invalidates its pixels. Placements share textures, and unused textures
are released from the cache. Frames carry owned placement geometry without
passing Ghostty handles across threads.

`terminal/png.rs` expands grayscale/alpha decoder output into the RGBA layout
required by Ghostty's PNG callback and rejects decoded images above the screen
budget. Treadle's daemon uses this same decoder source so both models accept
the same PNGs.

`Core::frame` includes placements in its change detection, including graphics
commands that leave all text cells unchanged. Geometry is recomputed through
Ghostty's placement API on each frame so scrollback and resize follow its pins.
The element maps source crops onto the full texture and clips the destination
to the grid. Three paint passes preserve Kitty's below-background,
below-text and above-text layers, including image/placement ID tie breaking.

Terminals enable a 64 MiB image budget, split into 32 MiB for each of Ghostty's
primary and alternate screens, and accept inline transfers.
File, temporary-file and shared-memory media are disabled because the public
API only offers booleans, with no allowed-directory policy.

The 0.8 Rust temporary-file getter/setter incorrectly use `bool` where the
pinned native ABI uses `GhosttyString`. Neither wrapper is called: the native
default is disabled, including after snapshot decode. File and shared-memory
booleans are explicitly set false. Tests transmit real temp-file commands to
verify refusal and preservation of the file without invoking the faulty getter.

The proposed upstream change is confined to the terminal module plus the
two feature dependencies. Treadle's integration tests are in
`app/tests/terminal_images.rs`; no Treadle overlay or app-specific palette is
needed.

Ghostty 0.8 exposes virtual-placement metadata and a row flag, but its
placement geometry API explicitly returns no viewport position for Unicode
placeholders. There is no resolved placeholder-cell iterator in this API.
Virtual placements are therefore omitted from painting in this patch;
ordinary cursor-anchored placements are supported. This limitation can be
removed upstream when resolved placeholder geometry is exported.

# Treadle menu radius patch

`Theme::menu_radius` and `Theme::menu_row_radius` (both `Option<Pixels>`)
override the radius of menu, select list, popover and palette panels and of
their row highlights. `None` keeps upstream's `radius_xl` and `radius_sm`.
The derived values are `ThemeTokens::menu_radius` and `menu_row_radius`,
applied to the window's tokens and every scope's; `MenuLook` reads them.
A dialog also draws from `MenuLook`, so it reads `radius_xl` directly and
keeps its large corners. Treadle sets 6px panels and 3px rows to match its
select field.

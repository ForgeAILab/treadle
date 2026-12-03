# Settings accessibility and first mouse

## macOS activation and `cua ax`

gpui-cn 0.8.0 enables gpui-kit's `gpui-fast` backend by default. The locked
gpui-fast 0.1.12 / gpui-fast-macos 0.1.12 backend installs an
`accesskit_macos::SubclassingAdapter` in `PlatformWindow::a11y_init`.
Treadle uses `gpui_kit::application()` with the normal accessible application
constructor; there is no feature or runtime switch to enable in this app.

The first macOS accessibility query activates the adapter. GPUI's activation
callback returns an initial window-only tree and schedules `window.refresh()`;
the next accessible frame publishes the controls. A single immediate traversal
can therefore show only an unnamed AXGroup and native traffic-light buttons.
`treadle cua ax` polls every 50ms until the content tree has a labelled descendant
or the existing five-second traversal deadline expires. Native window controls,
help text and control values do not end this activation wait. The first command
therefore includes the GPUI names when its first accessible frame arrives within
that deadline. It returns the last native tree for an app that never supplies
labels, and does not retry native errors.

AccessKit names map to AXTitle (`label`); control values map to AXValue (`value`).
Descriptions may map to AXHelp (`help`), so the CLI also includes that attribute.
Sidebar rows, terminal tabs, Settings navigation and buttons keep their existing
roles and accessible labels. No Treadle-only element registry is needed.

The activation regression tests simulate the initial and populated native
trees. Actual native output still needs the fixture commands in
`docs/computer-use-checks.md`; builder tests alone do not establish AX delivery.

## Element labels

The locked gpui-fast 0.1.12 accessibility guide (`src/_accessibility.rs`)
requires both a stable element ID and an explicit role to include an element
in the AccessKit tree. A raw string child is not an accessible static label,
and a button's custom children do not supply gpui-cn's `label` property.

The app uses these public APIs from `StatefulInteractiveElement`:

- `role`, `aria_label` and stable `id` for groups, read-only labels and panels;
- `Role::Heading` and `aria_level` for section headings;
- `Role::Tab`, `aria_selected` and `accessibility_label` on gpui-kit's base
  buttons for navigation;
- the packaged Input, Select, Switch and Button `accessibility_label` methods
  for controls. Input/Select/Switch retain their native value/action handling.

Label IDs are scoped by stable row IDs. Profile rows distinguish Treadle names
from native API names, so identical visible names do not collide. The tests
call the actual GPUI `Element::write_a11y_info` method and inspect the resulting
AccessKit heading, label and read-only source properties without opening a
window. Native VoiceOver traversal still needs the separate signed-app check.

## Label-for boundary

gpui-cn 0.7.2 `Label::for_field` focuses an InputState when its visible caption
is clicked. Its renderer does not set an AccessKit labelled-by relation. The
supplied Field/Select/Switch builders have no `aria_labelledby`/label-for
relationship setter, so the app supplies their accessible names directly.
It does not claim that a focus helper creates a native label association.

There is also no `aria_disabled` setter on this version's base Button builder.
Its `disabled` option suppresses focus/activation, but its own accessibility
test records that it does not set AccessKit's disabled flag. The app does not
claim that flag is exposed; the selected state added to nav tabs is the real
`aria_selected` property and those tabs are never disabled.

## First mouse

`gpui-pre-macos 0.3.9/src/window.rs::accepts_first_mouse` returns `YES` and
marks the next primary mouse-down with `first_mouse = true`. GPUI passes this
event through; there is no missing Settings WindowOptions opt-in to enable.

The old nav used gpui-cn's animated button and selected only on click release,
through the hover-dependent mouse-down/up bookkeeping. Navigation now uses
full-width base buttons without that animated press state, selects on primary
mouse-down, and activates the window at the same time. Keyboard and AccessKit
click handlers use the same idempotent page-selection method. This removes
the mouse-up/hover dependency without adding a fabricated first-mouse API.

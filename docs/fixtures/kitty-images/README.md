# Kitty terminal verification

Captured in an isolated native app fixture at 1441 × 920 through `treadle cua`.
Neither `kitten`, `chafa`, `timg` nor `viu` was installed, so the fixture shell
ran [scripts/kitty-fixture.py](../../../scripts/kitty-fixture.py).

- [placements.png](placements.png): raw RGBA and PNG show matching four-color
  images in 16 × 6 cells. The right placement samples only the blue quarter.
  The lower left image is below text; the lower right image covers its text.
- [placements.json](placements.json): actual `peek root.2 --json` response with
  the five live placements, resolved crops, cell coordinates and z-indices.
- [screenshot-show.png](screenshot-show.png): `treadle cua screenshot --show`
  ran inside the selected fixture shell. Its returned capture appears inline
  in the terminal, above its saved PNG path.
- [deleted.png](deleted.png) and [deleted.json](deleted.json): the script's
  `--delete` command removes every image; previously covered text becomes
  visible and `peek --json` returns an empty `images` array.

Use the fixture launch in [app/DESIGN.md](../../../app/DESIGN.md), select
Default, and create a shell with this command:

```sh
python3 /absolute/worktree/scripts/kitty-fixture.py
```

For the inline screenshot, keep that shell tab selected and run the matching
worktree CLI against the fixture daemon:

```sh
TREADLE_TASK=root TREADLE_SOCKET=/fixture/home/.treadle/run/socket \
  /absolute/worktree/target/debug/treadle cua screenshot --pid APP_PID --show
```

Run the fixture script again with `--delete` to inspect image deletion.
The fixture app was closed through `treadle cua close` after the captures.
The app's image tests cover replacement without a text update, parser write
boundaries, scrolling into scrollback and back, resize, reset, clear and
alternate-screen changes. Root tests cover storage limits, external-medium
refusal, metadata, reconnect, snapshots and screenshot protocol round trips.

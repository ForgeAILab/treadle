# t631 workspace report evidence

[workspace-report.png](workspace-report.png) is a native window capture of the
rebuilt Treadle app running a disposable single-project report fixture. Task t631
captured and inspected it during step 10, then opened and inspected it again in
review round 2. Screen Recording and Accessibility were granted. The fixture and
its private daemon were closed after capture.

The image shows a connected workspace report, its Summary navigation, settled
report title, checks section, completed step, Specs pane and Changes pane. The
report content is visible and readable. Initial background captures retained an
old Home frame; this image was taken after activating the fixture window and
confirming the populated report.

The launch used the task's rebuilt `app/target/debug/treadle-app`, its matching
`target/debug/treadle`, and these fixture arguments:

```text
--fixture /tmp/t631-review-fixture.BLGTbj --projects 1 --screen report
```

The app-report source has not changed since capture. Round 2's code changes are
backend merge-review gates and tests. Treadle capture records are
`b77e3737-dba6-4efa-877e-e3a58367e534` (step 10) and
`c505cbdd-2c08-42b5-9110-0023b433f0a5` (step 12).

For review evidence, inspect the PNG and associate it with the independent
reviewer's verdict using the `--image
docs/fixtures/plan-runner-deadlock/workspace-report.png` argument. A worker's step
capture does not populate a reviewer's own screenshot list automatically.

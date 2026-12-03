# Public releases

The first public release is a parentless commit made from a filtered `main`
tree. Later releases use the previous public tip as their only parent. Local
`main` keeps its history and the team's review evidence.

## Prepare and check the tree

Run from a checkout containing the reviewed `scripts/public-tree.sh` and
`scripts/public-tree.exclude`, with Git and Python 3 on `PATH`. The revision
selects the source tree; the script and exclude policy come from this checkout.
Commit policy changes and run `treadle check` before preparing a release.

```sh
tree=$(scripts/public-tree.sh main)
```

The script prints only the tree ID to stdout. It reports excluded file counts,
byte sizes and the resulting tree's content size on stderr. Its private index
leaves the checkout, real index and refs unchanged. It rejects exclusions still
named by code, tests, scripts, Rust includes or Xcode resources. References from
retained Markdown docs are warnings, so review those links before publishing.

The exclude file contains repository-rooted globs, one per line, with `#`
comments. `*` matches across directories; there is no negation. Keep assets,
icons and all build/test inputs, including pattern-selected resources. Xcode
automatically includes the PNGs under `ios/Tests`. When adding exclusions,
check directory readers and snapshot baselines as well as filename references;
keep uncertain inputs and record the reason in the policy comments.

Check out the tree outside the repository and build the root crate. Use the
prepared dependency caches needed by a normal offline build. This temporary
checkout is for the core build only.

```sh
checkout=$(mktemp -d /tmp/treadle-public.XXXXXX)
git archive --format=tar "$tree" > "$checkout/source.tar"
tar -xf "$checkout/source.tar" -C "$checkout"
rm "$checkout/source.tar"
(cd "$checkout" && cargo build --offline)
```

## First public commit

Create the v0.1.0 commit without a parent, then inspect it. These commands create
a commit object without updating any ref.

```sh
release_commit=$(printf '%s\n' 'Treadle v0.1.0' | git commit-tree "$tree")
git show --stat "$release_commit"
git rev-list --parents -1 "$release_commit"
```

The last command must print just the new commit ID, with no parent ID. To keep
a local `public` branch after inspection, create it only if it does not exist:

```sh
git update-ref refs/heads/public "$release_commit" ""
```

## Later public releases

Prepare and build a new tree with the same procedure. Resolve the previous
public tip and pass it as the sole parent, then inspect the result:

```sh
public_tip=$(git rev-parse --verify refs/heads/public)
release_commit=$(printf '%s\n' 'Treadle v0.1.1' | git commit-tree "$tree" -p "$public_tip")
git show --stat "$release_commit"
git rev-list --parents -1 "$release_commit"
```

The last command must show the new commit and exactly one parent, the previous
public tip. After inspection, advance the local branch only if its tip still
matches the one used above:

```sh
git update-ref refs/heads/public "$release_commit" "$public_tip"
```

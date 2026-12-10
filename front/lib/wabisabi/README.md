# wabisabi's theme, copied

The theme and tokens of wabisabi, the Flutter widget kit these front ends
share, copied from its release 0.2.4 (`lib/theme`, `lib/tokens`), under its BSD
3-Clause licence ([LICENSE](LICENSE)). Two changes: the files are
formatted by this package's `dart format`, and the fonts are named
`WabKai` and `WabMono`, declared in this package's `pubspec.yaml`, rather
than through the `packages/wabisabi/` prefix of a dependency. The analyzer
leaves the copy alone (`analysis_options.yaml`): its names are its own.

Of the fonts, only the regular weights come along (`fonts/wabisabi/`,
SIL OFL 1.1, texts beside them): the medium weight of WabKai would add
another 15 MB to a page that loads it whole.

This copy is temporary: once the kit can be a dependency of this
repository, the page takes it from there instead.

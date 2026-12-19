# wabisabi's theme, copied

The theme and tokens of wabisabi, the Flutter widget kit these front ends
share, copied from its release 0.2.4 (`lib/theme`, `lib/tokens`), under its BSD
3-Clause licence ([LICENSE](LICENSE)). Three changes: the files are
formatted by this package's `dart format`, and the fonts are named
`WabKai` and `WabMono`, declared in this package's `pubspec.yaml`, rather
than through the `packages/wabisabi/` prefix of a dependency. The third,
WenKai whole loaded late, is below. The analyzer
leaves the copy alone (`analysis_options.yaml`): its names are its own.

Of the fonts, only the regular weights come along (`fonts/wabisabi/`,
SIL OFL 1.1, texts beside them): the medium weight of WabKai would add
another 15 MB to a page that loads it whole.

WabKai (LXGW WenKai TC) is 15 MB, and a page fetches every font its
`pubspec.yaml` declares before its first frame. So here `WabKai` is only
its Latin cut, `WabKai-Latin.ttf` (220 KB: Latin, punctuation, arrows and
the like), and the whole font is an asset that `lib/main.dart` loads as
`WabKaiFull` once the first frame is drawn. `kWabKaiFallback` names it
second, after `WabKai`. The cut
is made from the whole font with fontTools:

```sh
pyftsubset fonts/wabisabi/WabKai-Regular.ttf --layout-features='*' \
  --unicodes='U+0000-024F,U+02B0-036F,U+2000-206F,U+20A0-20CF,U+2100-214F,U+2190-23FF,U+25A0-25FF,U+FFFD' \
  --output-file=fonts/wabisabi/WabKai-Latin.ttf
```

This copy is temporary: once the kit can be a dependency of this
repository, the page takes it from there instead.

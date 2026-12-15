// The reader: the pages of one volume, one at a time or two side by side,
// turned in the work's direction, zoomed and panned; on past a volume's end
// into the next; the next pages fetched ahead; and where this device is,
// kept as it reads.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'library.dart';
import 'library_client.dart' show Format;
import 'wabisabi/theme/wab_colors.dart';

/// At this width and wider, a screen wider than it is tall shows two
/// pages, unless the person chose otherwise for the work.
const twoPageWidth = 840.0;

/// The views of a volume of `pages` pages: each view one page, or with
/// `two`, two facing pages, pairing from page `pairFrom` (a first page
/// before it stands alone).
List<List<int>> viewsOf(int pages, {required bool two, required int pairFrom}) {
  if (!two) {
    return [
      for (var p = 1; p <= pages; p++) [p],
    ];
  }
  final views = <List<int>>[];
  var p = 1;
  if (pairFrom == 2 && pages > 0) {
    views.add([1]);
    p = 2;
  }
  for (; p <= pages; p += 2) {
    views.add([p, if (p < pages) p + 1]);
  }
  return views;
}

/// Opens the reader on `work`: at `volume`'s first page, or where this
/// device was in it; with no `volume`, where this device was in the work,
/// or at its beginning.
Future<void> openReader(
  BuildContext context,
  Library library,
  Work work, {
  int? volume,
  int? page,
}) {
  final here = library.here(work);
  final v = volume ?? here?.volume ?? 0;
  final p = page ?? (here != null && here.volume == v ? here.page : 1);
  return Navigator.of(context).push(
    MaterialPageRoute<void>(
      builder: (_) => Reader(library: library, work: work, volume: v, page: p),
    ),
  );
}

class Reader extends StatefulWidget {
  const Reader({
    super.key,
    required this.library,
    required this.work,
    this.volume = 0,
    this.page = 1,
  });

  final Library library;
  final Work work;
  final int volume;
  final int page;

  @override
  State<Reader> createState() => _ReaderState();
}

class _ReaderState extends State<Reader> {
  late int _volume = widget.volume.clamp(0, widget.work.volumes.length - 1);
  late int _page = widget.page;
  bool _chrome = true;

  PageController? _pages;
  Object? _pagesFor;
  List<List<int>> _views = const [];

  final _zoom = TransformationController();
  bool _zoomed = false;

  Library get library => widget.library;
  Work get work => widget.work;
  Volume get volume => work.volumes[_volume];
  Direction get direction => library.directionOf(work);

  @override
  void initState() {
    super.initState();
    _page = _page.clamp(1, volume.pages < 1 ? 1 : volume.pages);
    _zoom.addListener(() {
      final zoomed = _zoom.value.getMaxScaleOnAxis() > 1.01;
      if (zoomed != _zoomed) setState(() => _zoomed = zoomed);
    });
    // Opening counts as reading; said once the frame that opens it is
    // built, since the work's page listens to the same library.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _remember(_volume, _page);
      _prefetch();
    });
  }

  @override
  void dispose() {
    unawaited(library.leave());
    _pages?.dispose();
    _zoom.dispose();
    super.dispose();
  }

  int get _at {
    final i = _views.indexWhere((v) => v.contains(_page));
    return i < 0 ? 0 : i;
  }

  /// A page came into view, by a swipe, a key or the slider.
  void _land(int view) {
    if (view < 0 || view >= _views.length) return;
    final page = _views[view].first;
    if (page == _page) return;
    setState(() => _page = page);
    _remember(_volume, page);
    WidgetsBinding.instance.addPostFrameCallback((_) => _prefetch());
  }

  /// How many pages past those shown are fetched ahead.
  static const ahead = 2;

  /// Asks for the pages after those shown, so that a turn finds them come.
  void _prefetch() {
    if (!mounted || _views.isEmpty || !volume.readable) return;
    final last = _views[_at].last;
    for (var p = last + 1; p <= last + ahead && p <= volume.pages; p++) {
      library.source.prefetch(work, volume, p);
    }
  }

  void _goto(int volume, int page) {
    // A volume with no pages is at its page 1, which says so.
    page = page.clamp(1, math.max(1, work.volumes[volume].pages));
    _zoom.value = Matrix4.identity();
    setState(() {
      _volume = volume;
      _page = page;
      _chrome = false;
    });
    _remember(volume, page);
    WidgetsBinding.instance.addPostFrameCallback((_) => _prefetch());
  }

  /// Whether pages are shown two at a time, as the last layout chose.
  bool _two = false;

  /// Keeps where this device is: at `page` of volume `v`, and whether the
  /// view that page is in shows the volume's last page.
  void _remember(int v, int page) {
    final of = work.volumes[v];
    final through =
        of.readable &&
        viewsOf(
          of.pages,
          two: _two,
          pairFrom: work.pairFrom,
        ).any((view) => view.contains(page) && view.contains(of.pages));
    unawaited(library.remember(work, v, page, through: through));
  }

  /// Turns `by` views on: past the last one into the next volume, before
  /// the first into the one before.
  void _turn(int by) {
    final to = _at + by;
    if (to < 0) {
      if (_volume > 0) {
        _goto(_volume - 1, work.volumes[_volume - 1].pages);
      }
      return;
    }
    if (to >= _views.length) {
      if (_volume + 1 < work.volumes.length) _goto(_volume + 1, 1);
      return;
    }
    _zoom.value = Matrix4.identity();
    if (_chrome) setState(() => _chrome = false);
    _pages?.jumpToPage(to);
  }

  /// A turn toward the left of the screen: on, in a book read right to
  /// left.
  void _left() => _turn(direction == Direction.rtl ? 1 : -1);
  void _right() => _turn(direction == Direction.rtl ? -1 : 1);

  KeyEventResult _key(FocusNode _, KeyEvent e) {
    if (e is! KeyDownEvent && e is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    final k = e.logicalKey;
    if (k == LogicalKeyboardKey.arrowLeft) {
      _left();
    } else if (k == LogicalKeyboardKey.arrowRight) {
      _right();
    } else if (k == LogicalKeyboardKey.pageDown ||
        k == LogicalKeyboardKey.space) {
      _turn(1);
    } else if (k == LogicalKeyboardKey.pageUp) {
      _turn(-1);
    } else if (k == LogicalKeyboardKey.home) {
      _pages?.jumpToPage(0);
    } else if (k == LogicalKeyboardKey.end) {
      _pages?.jumpToPage(_views.length - 1);
    } else if (k == LogicalKeyboardKey.digit0) {
      _zoom.value = Matrix4.identity();
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  void _tap(TapUpDetails d, double width) {
    final x = d.localPosition.dx;
    if (x < width / 3) {
      _left();
    } else if (x > width * 2 / 3) {
      _right();
    } else {
      setState(() => _chrome = !_chrome);
    }
  }

  /// The controller for the views as they are laid out now; a new one,
  /// at the page shown, whenever the layout changes.
  void _layout(List<List<int>> views, Object key) {
    _views = views;
    if (key == _pagesFor) return;
    final old = _pages;
    _pages = PageController(initialPage: _at);
    _pagesFor = key;
    if (old != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => old.dispose());
    }
  }

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    return ListenableBuilder(
      listenable: library,
      builder: (context, _) => Scaffold(
        backgroundColor: wab.backgroundColor,
        body: Focus(
          autofocus: true,
          onKeyEvent: _key,
          child: LayoutBuilder(
            builder: (context, box) {
              final two =
                  work.scan == Scan.leaf &&
                  (library.twoPagesOf(work) ??
                      (box.maxWidth > box.maxHeight &&
                          box.maxWidth >= twoPageWidth));
              final rtl = direction == Direction.rtl;
              if (two != _two && _views.isNotEmpty) {
                // One page or two is what is on the screen: a last page
                // brought there so is read as much as one turned to.
                WidgetsBinding.instance.addPostFrameCallback(
                  (_) => _remember(_volume, _page),
                );
              }
              _two = two;
              _layout(
                volume.readable
                    ? viewsOf(volume.pages, two: two, pairFrom: work.pairFrom)
                    : const [
                        [1],
                      ],
                (_volume, two, work.pairFrom, rtl),
              );
              return Stack(
                children: [
                  Positioned.fill(
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTapUp: (d) => _tap(d, box.maxWidth),
                      child: InteractiveViewer(
                        transformationController: _zoom,
                        panEnabled: _zoomed,
                        maxScale: 6,
                        child: PageView.builder(
                          // A new layout is a new scroll position too:
                          // swapping controllers alone keeps the old offset.
                          key: ValueKey(_pagesFor),
                          controller: _pages,
                          // A book read right to left opens at the right:
                          // the next page comes in from the left.
                          reverse: rtl,
                          physics: _zoomed
                              ? const NeverScrollableScrollPhysics()
                              : const PageScrollPhysics(),
                          itemCount: _views.length,
                          onPageChanged: _land,
                          itemBuilder: (context, i) => _view(_views[i], rtl),
                        ),
                      ),
                    ),
                  ),
                  if (_chrome) ...[
                    Positioned(
                      top: 0,
                      left: 0,
                      right: 0,
                      child: _top(context, two),
                    ),
                    if (volume.readable)
                      Positioned(
                        bottom: 0,
                        left: 0,
                        right: 0,
                        child: _bottom(context, rtl),
                      ),
                  ],
                ],
              );
            },
          ),
        ),
      ),
    );
  }

  /// One view: a page, or two side by side, the earlier on the right in a
  /// book read right to left.
  Widget _view(List<int> pages, bool rtl) {
    if (!volume.readable) return _unreadable(context);
    final shown = rtl ? pages.reversed.toList() : pages;
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(_margin),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final p in shown)
              Flexible(
                child: KeyedSubtree(
                  key: ValueKey('page $_volume:$p'),
                  child: library.source.page(work, volume, p),
                ),
              ),
          ],
        ),
      ),
    );
  }

  /// A volume whose pages are not images: said so, and the way on is a
  /// turn into the next.
  Widget _unreadable(BuildContext context) => Center(
    child: Padding(
      padding: const EdgeInsets.all(32),
      child: Text(
        volume.pages < 1
            ? 'This has no pages to show.'
            : volume.format == Format.epub
            ? 'This is an EPUB, which cannot be read here yet.'
            : 'This is in a form that cannot be read here yet.',
        key: ValueKey('unreadable $_volume'),
        textAlign: TextAlign.center,
        style: Theme.of(context).textTheme.titleMedium,
      ),
    ),
  );

  Widget _top(BuildContext context, bool two) {
    final wab = WabColors.of(context);
    final rtl = direction == Direction.rtl;
    return Material(
      color: wab.surfaceColor.withValues(alpha: 0.92),
      child: SafeArea(
        bottom: false,
        child: Row(
          children: [
            const BackButton(),
            Expanded(
              child: Text(
                work.multiVolume
                    ? '${work.title} · ${volume.label}'
                    : work.title,
                overflow: TextOverflow.ellipsis,
                style: Theme.of(context).textTheme.titleMedium,
              ),
            ),
            if (work.multiVolume)
              PopupMenuButton<int>(
                tooltip: 'Volumes',
                icon: const Icon(Icons.library_books_outlined),
                onSelected: (v) => _goto(v, 1),
                itemBuilder: (_) => [
                  for (final (n, v) in work.volumes.indexed)
                    CheckedPopupMenuItem(
                      value: n,
                      checked: n == _volume,
                      child: Text(v.label),
                    ),
                ],
              ),
            IconButton(
              tooltip: rtl
                  ? 'Pages turn right to left'
                  : 'Pages turn left to right',
              icon: Icon(
                rtl
                    ? Icons.format_textdirection_r_to_l
                    : Icons.format_textdirection_l_to_r,
              ),
              onPressed: () => library.turnDirection(work),
            ),
            if (work.scan == Scan.leaf)
              IconButton(
                tooltip: two ? 'Two pages' : 'One page',
                icon: Icon(two ? Icons.menu_book : Icons.description_outlined),
                onPressed: () => library.setTwoPages(work, !two),
              ),
            const SizedBox(width: _margin),
          ],
        ),
      ),
    );
  }

  Widget _bottom(BuildContext context, bool rtl) {
    final wab = WabColors.of(context);
    final view = _views.isEmpty ? const [1] : _views[_at];
    final shown = view.length == 2 ? '${view[0]}–${view[1]}' : '${view[0]}';
    return Material(
      color: wab.surfaceColor.withValues(alpha: 0.92),
      child: SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: _margin * 2),
          child: Row(
            children: [
              Expanded(
                // The bar fills from the side the book starts on.
                child: Directionality(
                  textDirection: rtl ? TextDirection.rtl : TextDirection.ltr,
                  child: Slider(
                    value: _page.toDouble(),
                    min: 1,
                    max: volume.pages < 2 ? 2 : volume.pages.toDouble(),
                    onChanged: (v) {
                      final page = v.round().clamp(1, volume.pages);
                      final i = _views.indexWhere((w) => w.contains(page));
                      if (i >= 0) _pages?.jumpToPage(i);
                    },
                  ),
                ),
              ),
              Text(
                '$shown / ${volume.pages}',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            ],
          ),
        ),
      ),
    );
  }
}

const _margin = 8.0;

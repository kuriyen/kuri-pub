// A library made up for the prototype, shown where the home's library cannot
// be reached, and read by the tests: works kept as the depot's proposal
// keeps them (docs/media-front.md), a manifest per volume and a list for a
// work in many, read by `Work.fromManifests`; and pages drawn here, not
// scanned. The titles are of classical works; every other fact about them
// (volumes, pages, the direction of a scan) is invented for the sample.

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'depot.dart' show Dep, Digest, Manifest;
import 'library.dart';
import 'wabisabi/theme/wab_colors.dart';

const _noDigest = Digest('sha256', '');

Manifest _manifest(
  String name,
  Map<String, String> meta, {
  List<Dep> deps = const [],
}) => Manifest(
  kind: bookKind,
  name: name,
  version: '1',
  digest: _noDigest,
  files: const [],
  deps: deps,
  meta: meta,
);

/// A work in `count` volumes of `pages` pages, kept as a list naming them,
/// or as one volume when `count` is 1.
(Manifest?, List<Manifest>) _work(
  String title,
  Map<String, String> meta, {
  int count = 1,
  int pages = 24,
  List<String>? labels,
}) {
  const numbers = '一二三四五六七八九十';
  String label(int n) => labels?[n] ?? '第${n < 10 ? numbers[n] : '${n + 1}'}冊';
  if (count == 1) {
    return (
      null,
      [
        _manifest(title, {
          'book.title': title,
          'book.pages': '$pages',
          ...meta,
        }),
      ],
    );
  }
  final volumes = [
    for (var n = 0; n < count; n++)
      _manifest('$title ${label(n)}', {
        'book.volume': label(n),
        'book.pages': '$pages',
      }),
  ];
  return (
    _manifest(
      title,
      {'book.title': title, ...meta},
      deps: [for (final v in volumes) Dep(bookKind, v.name, v.version)],
    ),
    volumes,
  );
}

final _works = [
  _work('三國志', {
    'book.author': '陳壽 撰　裴松之 注',
    'book.edition': '刻本',
    'book.collection': '史部/正史',
    'book.direction': 'rtl',
    'book.lang': 'lzh',
  }, count: 6),
  _work('史記', {
    'book.author': '司馬遷 撰',
    'book.edition': '刻本',
    'book.collection': '史部/正史',
    'book.direction': 'rtl',
    'book.pair': '1',
    'book.lang': 'lzh',
  }, count: 4),
  _work('书目答问', {
    'book.author': '張之洞 撰',
    'book.collection': '史部/目錄',
    'book.direction': 'rtl',
    'book.lang': 'lzh',
  }, count: 2),
  _work('詩經', {
    'book.edition': '抄本',
    'book.collection': '經部',
    'book.direction': 'rtl',
    'book.scan': 'opening',
    'book.lang': 'lzh',
  }, pages: 16),
  _work('天工開物', {
    'book.author': '宋應星 撰',
    'book.collection': '子部/圖譜',
    'book.direction': 'rtl',
    'book.lang': 'lzh',
  }, count: 3),
  _work('三合便覽', {
    'book.edition': '刻本',
    'book.collection': '滿蒙文',
    'book.direction': 'ltr',
    'book.lang': 'mnc,mn-Mong,lzh',
  }, count: 2),
];

/// The prototype's library: the works above, their pages drawn by
/// [SamplePage].
class SampleLibrary extends LibrarySource {
  @override
  Future<({List<Work> works, bool more})> catalogue({
    int page = 1,
    LibraryShelf? on,
  }) async => (
    works: [
      if (page == 1)
        for (final (list, volumes) in _works) Work.fromManifests(list, volumes),
    ],
    more: false,
  );

  @override
  Widget page(Work work, Volume volume, int page, {bool thumb = false}) =>
      SamplePage(work: work, volume: volume, page: page);
}

/// Where another device of the sample's was: a phone, last evening, in the
/// third volume of 三國志.
MemoryProgress sampleProgress() => MemoryProgress(
  seed: {
    '三國志': [
      Position(
        device: 'Phone',
        volume: 2,
        page: 11,
        at: DateTime.utc(2026, 12, 13, 13),
      ),
    ],
  },
);

/// A page as a scan of a thread-bound book looks, drawn: a frame, ruled
/// columns with runs of text as grey bars, and the centre strip (版心) on
/// the folded edge with the page's number. A volume's cover page is a
/// board with a title slip. Nothing in it is a scan.
class SamplePage extends StatelessWidget {
  const SamplePage({
    super.key,
    required this.work,
    required this.volume,
    required this.page,
  });

  final Work work;
  final Volume volume;
  final int page;

  @override
  Widget build(BuildContext context) {
    final wab = WabColors.of(context);
    final opening = work.scan == Scan.opening;
    final boards = [
      wab.accentColor,
      wab.woodyColor,
      wab.progressColor,
      wab.sealColor,
    ];
    return AspectRatio(
      aspectRatio: opening ? 1.36 : 0.68,
      child: CustomPaint(
        painter: _PagePainter(
          title: work.title,
          // A work in one volume has no volume to name on its slip.
          label: work.multiVolume ? volume.label : '',
          // A painter's text has no theme of its own: the page's face, so
          // that a CJK title is drawn in it and not left blank.
          face: Theme.of(context).textTheme.bodyMedium ?? const TextStyle(),
          page: page,
          cover: page == volume.cover,
          opening: opening,
          paper: wab.paperWhite,
          ink: wab.textColor,
          rule: wab.sealColor,
          board: boards[work.title.hashCode.abs() % boards.length],
        ),
      ),
    );
  }
}

class _PagePainter extends CustomPainter {
  _PagePainter({
    required this.title,
    required this.label,
    required this.face,
    required this.page,
    required this.cover,
    required this.opening,
    required this.paper,
    required this.ink,
    required this.rule,
    required this.board,
  });

  final String title;
  final String label;
  final TextStyle face;
  final int page;
  final bool cover;
  final bool opening;
  final Color paper;
  final Color ink;
  final Color rule;
  final Color board;

  @override
  void paint(Canvas canvas, Size size) {
    if (cover) return _cover(canvas, size);
    canvas.drawRect(Offset.zero & size, Paint()..color = paper);
    if (opening) {
      final half = Size(size.width / 2, size.height);
      _face(canvas, Offset.zero & half, centreOnRight: true, seed: page * 2);
      _face(
        canvas,
        Offset(half.width, 0) & half,
        centreOnRight: false,
        seed: page * 2 + 1,
      );
      canvas.drawLine(
        Offset(half.width, 0),
        Offset(half.width, size.height),
        Paint()
          ..color = ink.withValues(alpha: 0.12)
          ..strokeWidth = size.width * 0.01,
      );
    } else {
      // The front of a folio (odd pages) has its fold on the left.
      _face(canvas, Offset.zero & size, centreOnRight: page.isEven, seed: page);
    }
  }

  void _face(
    Canvas canvas,
    Rect r, {
    required bool centreOnRight,
    required int seed,
  }) {
    final frame = r.deflate(r.width * 0.08);
    final line = Paint()
      ..color = rule.withValues(alpha: 0.7)
      ..style = PaintingStyle.stroke
      ..strokeWidth = math.max(0.5, r.width * 0.004);
    canvas.drawRect(frame, line..strokeWidth = line.strokeWidth * 2);
    line.strokeWidth /= 2;
    final strip = frame.width * 0.12;
    final centre = centreOnRight
        ? Rect.fromLTWH(frame.right - strip, frame.top, strip, frame.height)
        : Rect.fromLTWH(frame.left, frame.top, strip, frame.height);
    canvas.drawRect(centre, line);
    // The fish tail (魚尾) a third down the strip.
    final tail = Path()
      ..moveTo(centre.left, centre.top + centre.height * 0.3)
      ..lineTo(centre.center.dx, centre.top + centre.height * 0.34)
      ..lineTo(centre.right, centre.top + centre.height * 0.3)
      ..close();
    canvas.drawPath(tail, Paint()..color = rule.withValues(alpha: 0.7));
    final number = TextPainter(
      text: TextSpan(
        text: '$page',
        style: face.copyWith(
          color: ink.withValues(alpha: 0.8),
          fontSize: math.max(6, centre.width * 0.5),
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();
    number.paint(
      canvas,
      Offset(
        centre.center.dx - number.width / 2,
        centre.bottom - centre.height * 0.12,
      ),
    );
    number.dispose();

    final text = centreOnRight
        ? Rect.fromLTRB(frame.left, frame.top, centre.left, frame.bottom)
        : Rect.fromLTRB(centre.right, frame.top, frame.right, frame.bottom);
    const columns = 9;
    final w = text.width / columns;
    final bar = Paint()..color = ink.withValues(alpha: 0.55);
    final random = math.Random(seed * 7919 + title.hashCode);
    for (var c = 0; c < columns; c++) {
      final x = text.left + c * w;
      if (c > 0) {
        canvas.drawLine(Offset(x, text.top), Offset(x, text.bottom), line);
      }
      var y = text.top + text.height * 0.03;
      while (y < text.bottom - text.height * 0.08) {
        final run = text.height * (0.08 + random.nextDouble() * 0.5);
        final end = math.min(y + run, text.bottom - text.height * 0.03);
        canvas.drawRRect(
          RRect.fromRectAndRadius(
            Rect.fromLTRB(x + w * 0.28, y, x + w * 0.72, end),
            Radius.circular(w * 0.1),
          ),
          bar,
        );
        y = end + text.height * (0.04 + random.nextDouble() * 0.1);
        if (random.nextDouble() < 0.25) break;
      }
    }
  }

  void _cover(Canvas canvas, Size size) {
    canvas.drawRect(Offset.zero & size, Paint()..color = board);
    // The title slip, top left as on a thread-bound book's cover.
    final slip = Rect.fromLTWH(
      size.width * 0.1,
      size.height * 0.06,
      size.width * 0.2,
      size.height * 0.55,
    );
    canvas.drawRect(slip, Paint()..color = paper);
    final chars = [
      ...title.characters,
      if (label.isNotEmpty) ...[' ', ...label.characters],
    ];
    final em = math.min(slip.width * 0.7, slip.height * 0.9 / chars.length);
    var y = slip.top + em * 0.4;
    for (final c in chars) {
      final t = TextPainter(
        text: TextSpan(
          text: c,
          style: face.copyWith(color: ink, fontSize: em),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
      t.paint(canvas, Offset(slip.center.dx - t.width / 2, y));
      y += em * 1.02;
      t.dispose();
    }
  }

  @override
  bool shouldRepaint(_PagePainter old) =>
      old.title != title ||
      old.label != label ||
      old.face != face ||
      old.page != page ||
      old.cover != cover ||
      old.opening != opening ||
      old.paper != paper ||
      old.ink != ink ||
      old.rule != rule ||
      old.board != board;
}

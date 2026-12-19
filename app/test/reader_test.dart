// The reader: two pages in the order the work is read, a folio whole or an
// opening as bound, a scan of openings never paired, the keys and the sides
// of the screen turning the way the book does, and on past a volume's end.

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_pub_front/library.dart';
import 'package:kuri_pub_front/reader.dart';
import 'package:kuri_pub_front/sample_library.dart';
import 'package:kuri_pub_front/wabisabi/theme/wab_theme.dart';

/// A screen wide enough for two pages, and a phone's.
const wide = Size(1400, 1000);
const phone = Size(400, 800);

Future<(Library, Work)> sample(String title) async {
  final library = Library(
    SampleLibrary(),
    MemoryProgress(),
    now: () => DateTime.utc(2026, 12, 14),
  );
  await library.load();
  return (library, library.works.firstWhere((w) => w.title == title));
}

Future<void> read(
  WidgetTester tester,
  Library library,
  Work work, {
  Size size = wide,
  int volume = 0,
  int page = 1,
}) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      theme: WabTheme.materialTheme(lightTheme: true),
      home: Reader(
        key: ValueKey(work.key),
        library: library,
        work: work,
        volume: volume,
        page: page,
      ),
    ),
  );
  await tester.pumpAndSettle();
}

Finder page(int volume, int page) => find.byKey(ValueKey('page $volume:$page'));

/// Whether page `a` stands to the left of page `b` of the first volume.
bool leftOf(WidgetTester tester, int a, int b) =>
    tester.getCenter(page(0, a)).dx < tester.getCenter(page(0, b)).dx;

Future<void> key(WidgetTester tester, LogicalKeyboardKey k) async {
  await tester.sendKeyEvent(k);
  await tester.pumpAndSettle();
}

void main() {
  test('views pair from the page the work says', () {
    expect(viewsOf(5, two: false, pairFrom: 2), [
      [1],
      [2],
      [3],
      [4],
      [5],
    ]);
    expect(viewsOf(5, two: true, pairFrom: 2), [
      [1],
      [2, 3],
      [4, 5],
    ]);
    expect(viewsOf(5, two: true, pairFrom: 1), [
      [1, 2],
      [3, 4],
      [5],
    ]);
  });

  testWidgets('two pages of a book read right to left put the earlier on '
      'the right; left to right, on the left', (tester) async {
    final (library, rtl) = await sample('三國志');
    await read(tester, library, rtl, page: 2);
    expect(page(0, 2), findsOneWidget);
    expect(page(0, 3), findsOneWidget);
    expect(leftOf(tester, 3, 2), isTrue);

    final (_, ltr) = await sample('三合便覽');
    await read(tester, library, ltr, page: 2);
    expect(page(0, 3), findsOneWidget);
    expect(leftOf(tester, 2, 3), isTrue);
  });

  testWidgets('a work paired from its first page shows each folio whole', (
    tester,
  ) async {
    final (library, work) = await sample('史記');
    await read(tester, library, work);
    expect(page(0, 1), findsOneWidget);
    expect(page(0, 2), findsOneWidget, reason: '1 and 2 are one folio');
  });

  testWidgets('a scan of openings is never paired again', (tester) async {
    final (library, work) = await sample('詩經');
    await read(tester, library, work, page: 2);
    expect(page(0, 2), findsOneWidget);
    expect(page(0, 3), findsNothing);
    expect(find.byTooltip('Two pages'), findsNothing);
  });

  testWidgets('the left arrow and the left of the screen turn on in a book '
      'read right to left, back in one read left to right', (tester) async {
    final (library, rtl) = await sample('三國志');
    await read(tester, library, rtl, size: phone);
    expect(page(0, 1), findsOneWidget);
    await key(tester, LogicalKeyboardKey.arrowLeft);
    expect(page(0, 2), findsOneWidget);
    await key(tester, LogicalKeyboardKey.arrowRight);
    expect(page(0, 1), findsOneWidget);
    await tester.tapAt(const Offset(20, 400));
    await tester.pumpAndSettle();
    expect(page(0, 2), findsOneWidget);

    final (_, ltr) = await sample('三合便覽');
    await read(tester, library, ltr, size: phone);
    await key(tester, LogicalKeyboardKey.arrowRight);
    expect(page(0, 2), findsOneWidget);
    await tester.tapAt(const Offset(20, 400));
    await tester.pumpAndSettle();
    expect(page(0, 1), findsOneWidget);
  });

  testWidgets('turning the direction round here turns the arrows with it', (
    tester,
  ) async {
    final (library, work) = await sample('三國志');
    await read(tester, library, work, size: phone);
    await tester.tap(find.byTooltip('Pages turn right to left'));
    await tester.pumpAndSettle();
    expect(find.byTooltip('Pages turn left to right'), findsOneWidget);
    await key(tester, LogicalKeyboardKey.arrowRight);
    expect(page(0, 2), findsOneWidget);
    expect(library.directionOf(work), Direction.ltr);
    expect(work.direction, Direction.rtl, reason: 'the work is unchanged');
  });

  testWidgets('past a volume\'s last page is the next volume, and where '
      'this device is goes with it', (tester) async {
    final (library, work) = await sample('三國志');
    final last = work.volumes.first.pages;
    await read(tester, library, work, size: phone, page: last);
    expect(page(0, last), findsOneWidget);

    await key(tester, LogicalKeyboardKey.pageDown);
    expect(page(1, 1), findsOneWidget);
    expect(find.text('三國志 · 第二冊'), findsNothing, reason: 'chrome hides');
    expect(library.here(work)?.volume, 1);
    expect(library.here(work)?.page, 1);

    await key(tester, LogicalKeyboardKey.pageUp);
    expect(page(0, last), findsOneWidget, reason: 'and back');
    expect(library.here(work)?.volume, 0);
    expect(library.here(work)?.page, last);
  });
}

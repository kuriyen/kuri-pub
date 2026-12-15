// The library: the page's places around it, works read from the proposed
// meta keys, collections and search, a work's volumes, and another device's
// place offered without taking this one's.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/library.dart';
import 'package:kuri_pub_front/library_view.dart';
import 'package:kuri_pub_front/main.dart';
import 'package:kuri_pub_front/nexus.dart';
import 'package:kuri_pub_front/patch.dart';
import 'package:kuri_pub_front/sample_library.dart';
import 'package:kuri_pub_front/shelf.dart' as patch show Shelf;
import 'package:shared_preferences/shared_preferences.dart';

import 'memory_depot.dart';

Manifest book(String name, Map<String, String> meta) => Manifest(
  kind: bookKind,
  name: name,
  version: '1',
  digest: const Digest('sha256', ''),
  files: const [],
  deps: const [],
  meta: meta,
);

/// The page on an empty depot with the sample library, at `size`.
Future<Library> openPage(WidgetTester tester, Size size) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  SharedPreferences.setMockInitialValues({});
  final front = Front();
  await tester.runAsync(() => front.openOn(Depot(MemoryDepot())));
  late Library library;
  await tester.pumpWidget(
    KuriPub(
      front: front,
      shelfFor: (d) => patch.Shelf(
        d,
        fetch: (_, _) async => throw StateError('no Nexus in this test'),
        openKeys: NexusKey.open,
      ),
      hooks: PatchHooks(openLink: (_) {}, pickArchive: () async => null),
      libraryFor: (_) => library = Library(
        SampleLibrary(),
        sampleProgress(),
        now: () => DateTime.utc(2026, 12, 14),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return library;
}

/// The titles on the shelf, in their order there.
List<String> shelved(WidgetTester tester) => [
  for (final c in tester.widgetList<BookCover>(find.byType(BookCover)))
    c.work.title,
];

void main() {
  group('a work from the depot\'s manifests', () {
    test('a list speaks for the work, each volume for itself', () {
      final w = Work.fromManifests(
        book('三國志', {
          'book.title': '三國志',
          'book.author': '陳壽',
          'book.collection': '史部/ 正史 /',
          'book.direction': 'rtl',
          'book.pair': '1',
          'book.lang': 'lzh, mnc',
        }),
        [
          book('三國志 1', {
            'book.volume': '第一冊',
            'book.pages': '40',
            'book.direction': 'ltr',
          }),
          book('三國志 2', {'book.pages': '38', 'book.cover': '3'}),
        ],
      );
      expect(w.key, '三國志');
      expect(w.collection, ['史部', '正史']);
      expect(w.direction, Direction.rtl, reason: 'the list overrides');
      expect(w.pairFrom, 1);
      expect(w.langs, ['lzh', 'mnc']);
      expect([for (final v in w.volumes) v.label], ['第一冊', '2']);
      expect([for (final v in w.volumes) v.pages], [40, 38]);
      expect(w.volumes[1].cover, 3);
    });

    test('a volume alone is a work, read left to right unless it says', () {
      final w = Work.fromManifests(null, [
        book('x', {'book.pages': '9'}),
      ]);
      expect(w.title, 'x');
      expect(w.direction, Direction.ltr);
      expect(w.scan, Scan.leaf);
      expect(w.pairFrom, 2);
      expect(w.multiVolume, isFalse);
    });
  });

  group('the page\'s places', () {
    testWidgets('a wide page opens on the library, beside the patch tab and '
        'the depot', (tester) async {
      await openPage(tester, const Size(1400, 1000));
      expect(find.byType(NavigationRail), findsOneWidget);
      expect(find.byType(NavigationBar), findsNothing);
      expect(shelved(tester), contains('三國志'));

      await tester.tap(find.text('Depot'));
      await tester.pumpAndSettle();
      expect(find.text('The depot is empty.'), findsOneWidget);
      expect(find.byType(BookCover), findsNothing);

      await tester.tap(find.text('Patch'));
      await tester.pumpAndSettle();
      expect(find.byType(PatchTab), findsOneWidget);
    });

    testWidgets('a phone has the places in a bar under them, and a place '
        'keeps its search when the page changes shape', (tester) async {
      await openPage(tester, const Size(400, 800));
      expect(find.byType(NavigationBar), findsOneWidget);
      expect(find.byType(NavigationRail), findsNothing);

      await tester.enterText(find.byType(TextField), '天工');
      await tester.pumpAndSettle();
      expect(shelved(tester), ['天工開物']);
      final kept = tester.state(find.byType(LibraryTab));

      tester.view.physicalSize = const Size(1400, 1000);
      await tester.pumpAndSettle();
      expect(find.byType(NavigationRail), findsOneWidget);
      expect(
        tester.state(find.byType(LibraryTab)),
        same(kept),
        reason: 'the place itself is kept, not made again',
      );
      expect(
        tester.widget<TextField>(find.byType(TextField)).controller!.text,
        '天工',
      );
      expect(shelved(tester), ['天工開物']);
    });
  });

  group('the library', () {
    testWidgets('a collection narrows the shelf to it and those within it', (
      tester,
    ) async {
      await openPage(tester, const Size(1400, 1000));
      expect(shelved(tester), hasLength(6));

      await tester.tap(find.widgetWithText(ListTile, '史部'));
      await tester.pumpAndSettle();
      expect(shelved(tester), ['三國志', '史記', '书目答问']);

      await tester.tap(find.widgetWithText(ListTile, '正史'));
      await tester.pumpAndSettle();
      expect(shelved(tester), ['三國志', '史記']);
    });

    testWidgets('a search finds a title whatever form of its characters is '
        'typed', (tester) async {
      await openPage(tester, const Size(1400, 1000));
      await tester.enterText(find.byType(TextField), '書目');
      await tester.pumpAndSettle();
      expect(shelved(tester), ['书目答问']);

      await tester.enterText(find.byType(TextField), '三国');
      await tester.pumpAndSettle();
      expect(shelved(tester), ['三國志']);

      await tester.enterText(find.byType(TextField), '正史 司馬');
      await tester.pumpAndSettle();
      expect(shelved(tester), ['史記'], reason: 'every word, anywhere');
    });

    testWidgets('a work in many volumes lists them in order, and opens the '
        'one tapped', (tester) async {
      final library = await openPage(tester, const Size(1400, 1000));
      await tester.tap(find.widgetWithText(BookCover, '三國志'));
      await tester.pumpAndSettle();
      expect(find.byType(WorkPage), findsOneWidget);

      final labels = ['第一冊', '第二冊', '第三冊', '第四冊', '第五冊', '第六冊'];
      final ys = [for (final l in labels) tester.getCenter(find.text(l)).dy];
      expect(ys, orderedEquals([...ys]..sort()));

      await tester.tap(find.text('第四冊'));
      await tester.pumpAndSettle();
      expect(find.text('三國志 · 第四冊'), findsOneWidget);
      expect(find.byKey(const ValueKey('page 3:1')), findsOneWidget);
      final work = library.works.firstWhere((w) => w.key == '三國志');
      expect(library.here(work)?.volume, 3);
    });

    testWidgets('a work\'s page says which way its pages turn on this '
        'device', (tester) async {
      final library = await openPage(tester, const Size(1400, 1000));
      final work = library.works.firstWhere((w) => w.key == '三國志');
      await tester.tap(find.widgetWithText(BookCover, '三國志'));
      await tester.pumpAndSettle();
      expect(find.textContaining('right to left'), findsOneWidget);
      library.turnDirection(work);
      await tester.pumpAndSettle();
      expect(find.textContaining('left to right'), findsOneWidget);
    });

    testWidgets('another device\'s place is offered, and this one\'s is '
        'kept apart', (tester) async {
      final library = await openPage(tester, const Size(1400, 1000));
      expect(find.text('On Phone'), findsOneWidget, reason: 'reading row');

      await tester.tap(find.widgetWithText(BookCover, '三國志'));
      await tester.pumpAndSettle();
      expect(find.text('Read'), findsOneWidget);
      final phone = find.text('Phone: 第三冊, p. 11');
      expect(phone, findsOneWidget);

      await tester.tap(phone);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('page 2:11')), findsOneWidget);
      final work = library.works.firstWhere((w) => w.key == '三國志');
      expect(library.here(work)?.page, 11);
      expect(library.here(work)?.device, 'This browser');
    });
  });
}

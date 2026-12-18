// Downloading an app's files to this device: which versions offer it, a
// file's bytes assembled over `get`, asked again from where a stream stopped
// short or broke, and checked against the manifest's size and digest before
// anything is saved.

import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/download.dart';
import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/main.dart';
import 'package:kuri_pub_front/nexus.dart';
import 'package:kuri_pub_front/patch.dart';
import 'package:kuri_pub_front/shelf.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'memory_depot.dart';

/// Bytes enough to take several chunks of a stream: 300 KiB, none alike
/// for long.
final apk = Uint8List.fromList([for (var i = 0; i < 300 << 10; i++) i * 7]);

const androidMeta = {
  'abi': 'arm64-v8a',
  'signing': 'release',
  'commit': '0123abcd',
};

MemoryDepot home() => MemoryDepot()
  ..add(
    {
      'kind': 'app.android',
      'name': 'hello',
      'version': '1.0',
      'meta': androidMeta,
    },
    files: {'hello.apk': apk},
    channel: 'stable',
  )
  ..add(
    {'kind': 'mod.bg3', 'name': 'Camera', 'version': '1.0'},
    files: {'Camera.pak': Uint8List.fromList('camera'.codeUnits)},
  );

Manifest manifest(String kind, {List<FileEntry>? files, List<Dep>? deps}) =>
    Manifest(
      kind: kind,
      name: 'n',
      version: '1',
      digest: const Digest('sha256', ''),
      files: files ?? [FileEntry('a.apk', 1, Digest('sha256', ''))],
      deps: deps ?? const [],
      meta: const {},
    );

FileEntry entry(String path, Uint8List bytes) =>
    FileEntry(path, bytes.length, Digest('sha256', MemoryDepot.hexOf(bytes)));

void main() {
  group('which versions offer a download', () {
    test('an app\'s version with files does', () {
      expect(offersDownload(manifest('app.android')), isTrue);
      expect(offersDownload(manifest('app')), isTrue);
    });

    test('anything else does not', () {
      expect(offersDownload(manifest('mod.bg3')), isFalse);
      expect(offersDownload(manifest('bin.bg3')), isFalse);
      expect(offersDownload(manifest('apps')), isFalse);
      expect(offersDownload(manifest('application.x')), isFalse);
    });

    test('an app\'s list, or a version without files, does not', () {
      expect(offersDownload(manifest('app.android', files: [])), isFalse);
      expect(
        offersDownload(
          manifest(
            'app.android',
            files: [],
            deps: [const Dep('app.android', 'hello', '1.0')],
          ),
        ),
        isFalse,
      );
    });

    test('a file is saved under its last segment, an APK as one', () {
      expect(fileName('hello.apk'), 'hello.apk');
      expect(fileName('android/arm64/hello.apk'), 'hello.apk');
      expect(mediaType('hello.APK'), 'application/vnd.android.package-archive');
      expect(mediaType('notes'), 'application/octet-stream');
      // By the name it is saved under, as the file is.
      expect(
        mediaType('android/hello.apk/'),
        'application/vnd.android.package-archive',
      );
      expect(mediaType('v1.2/notes'), 'application/octet-stream');
    });

    test('a path with no last segment is saved under a fallback', () {
      expect(fileName('android/arm64/'), 'arm64');
      expect(fileName('a//b//'), 'b');
      expect(fileName('/'), 'download');
      expect(fileName(''), 'download');
    });
  });

  group('assembling a file', () {
    final bytes = Uint8List.fromList('one two three'.codeUnits);

    test('chunks in order make the file, checked', () {
      final a = Assembly(entry('f.txt', bytes));
      a.add(Uint8List.sublistView(bytes, 0, 4));
      expect(a.got, 4);
      expect(a.isWhole, isFalse);
      a.add(Uint8List.sublistView(bytes, 4));
      expect(a.isWhole, isTrue);
      expect(a.take(), bytes);
    });

    test('more than the manifest lists is refused', () {
      final a = Assembly(entry('f.txt', bytes));
      a.add(Uint8List.sublistView(bytes, 0, 10));
      expect(
        () => a.add(Uint8List.sublistView(bytes, 0, 10)),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            contains('more than the 13 bytes'),
          ),
        ),
      );
    });

    test('a file short of its size is not taken', () {
      final a = Assembly(entry('f.txt', bytes))
        ..add(Uint8List.sublistView(bytes, 0, 3));
      expect(() => a.take(), throwsA(isA<DownloadFault>()));
    });

    test('bytes that do not hash to the digest are not taken', () {
      final wrong = Uint8List.fromList('one two thre3'.codeUnits);
      final a = Assembly(entry('f.txt', bytes))..add(wrong);
      expect(
        () => a.take(),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            allOf(
              contains('does not match its digest'),
              contains(MemoryDepot.hexOf(bytes)),
              contains(MemoryDepot.hexOf(wrong)),
            ),
          ),
        ),
      );
    });

    test('an empty file is whole at once', () {
      final empty = Uint8List(0);
      expect(Assembly(entry('e', empty)).take(), isEmpty);
    });
  });

  group('fetching over get', () {
    late MemoryDepot depot;
    late List<Duration> waits;
    final file = entry('hello.apk', apk);

    setUp(() {
      depot = home();
      waits = [];
    });

    /// [fetchFile], its waits kept rather than slept.
    Future<Uint8List> fetch(FileEntry f, {void Function(int)? progress}) =>
        fetchFile(
          Depot(depot),
          f,
          progress: progress,
          pause: (d) async => waits.add(d),
        );

    test('one stream brings the file; no offset is sent', () async {
      final seen = <int>[];
      final got = await fetch(file, progress: seen.add);
      expect(got, apk);
      expect(depot.gets, [0]);
      expect(seen.last, apk.length);
      expect(seen, orderedEquals([...seen]..sort()));
      expect(depot.openGets, isEmpty, reason: 'the stream is closed');
    });

    test(
      'a stream that ends short is asked again from where it stopped',
      () async {
        depot.getCutsAfter = 100 << 10;
        final got = await fetch(file);
        expect(got, apk);
        expect(depot.gets, [0, 100 << 10, 200 << 10]);
        expect(waits, isEmpty, reason: 'a stream cut short is not broken');
        expect(depot.openGets, isEmpty, reason: 'each stream is closed');
      },
    );

    test('a stream that breaks is asked again from where it broke', () async {
      depot.getBreaksAfter = 128 << 10;
      final got = await fetch(file);
      expect(got, apk);
      expect(depot.gets, [0, 128 << 10, 256 << 10]);
      expect(waits, [downloadBackoff[0], downloadBackoff[0]]);
      expect(depot.openGets, isEmpty, reason: 'each stream is closed');
    });

    test('a stream that keeps breaking before a byte gives up', () async {
      depot.getBreaksAfter = 0;
      await expectLater(fetch(file), throwsA(isA<LinkError>()));
      expect(depot.gets, [0, 0, 0]);
      expect(waits, const [
        Duration(milliseconds: 200),
        Duration(milliseconds: 600),
      ]);
      expect(depot.openGets, isEmpty, reason: 'each stream is closed');
    });

    test('a refusal in the middle of a stream closes it', () async {
      depot
        ..getBreaksAfter = 64 << 10
        ..getBreak = const LinkError(
          fault: FaultCode.app,
          message: 'storage: the disk failed',
        );
      await expectLater(
        fetch(file),
        throwsA(isA<LinkError>().having((e) => e.fault, 'fault', isNotNull)),
      );
      expect(depot.gets, [0], reason: 'a refusal is not asked again');
      expect(waits, isEmpty);
      expect(depot.openGets, isEmpty, reason: 'the stream is closed');
    });

    test('a depot that sends too much has its stream closed', () async {
      final short = FileEntry('hello.apk', 1000, file.digest);
      await expectLater(fetch(short), throwsA(isA<DownloadFault>()));
      expect(depot.openGets, isEmpty, reason: 'the stream is closed');
    });

    test('a negative size is refused before anything is fetched', () async {
      final bad = FileEntry('hello.apk', -1, file.digest);
      await expectLater(
        fetch(bad),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            contains('a size of -1 bytes'),
          ),
        ),
      );
      expect(depot.gets, isEmpty);
    });

    test(
      'a digest other than sha256 is refused before anything is fetched',
      () async {
        final other = FileEntry(
          'hello.apk',
          apk.length,
          Digest('blake3', file.digest.hex),
        );
        await expectLater(
          fetch(other),
          throwsA(
            isA<DownloadFault>().having(
              (f) => f.message,
              'message',
              contains('its digest is blake3'),
            ),
          ),
        );
        expect(depot.gets, isEmpty);
      },
    );

    test('the depot\'s file shorter than listed is a fault', () async {
      depot.blobs[file.digest.hex] = Uint8List.sublistView(apk, 0, 1000);
      await expectLater(
        fetchFile(Depot(depot), file),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            contains('sent nothing after byte 1000'),
          ),
        ),
      );
      expect(depot.gets, [0, 1000]);
    });

    test('bytes that do not match the digest are a fault', () async {
      final damaged = Uint8List.fromList(apk)..[5000] ^= 1;
      depot.blobs[file.digest.hex] = damaged;
      await expectLater(
        fetchFile(Depot(depot), file),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            contains('does not match its digest'),
          ),
        ),
      );
    });

    test('a refusal is not asked again', () async {
      depot.denied = {'get'};
      await expectLater(fetch(file), throwsA(isA<LinkError>()));
      expect(depot.asked.where((m) => m == 'get'), hasLength(1));
      expect(depot.openGets, isEmpty);
    });

    test('an empty file is asked for too, and refused as any other', () async {
      final empty = entry('empty.apk', Uint8List(0));
      depot.denied = {'get'};
      await expectLater(
        fetchFile(Depot(depot), empty),
        throwsA(isA<LinkError>()),
      );
      depot.denied = {};
      await expectLater(
        fetchFile(Depot(depot), empty),
        throwsA(isA<DepotFault>().having((f) => f.code, 'code', 'not_found')),
      );
      expect(depot.asked.where((m) => m == 'get'), hasLength(2));
    });

    test('a depot without the blob says not_found', () async {
      final other = entry('other.apk', Uint8List.fromList([1, 2, 3]));
      await expectLater(
        fetchFile(Depot(depot), other),
        throwsA(isA<DepotFault>().having((f) => f.code, 'code', 'not_found')),
      );
    });

    test('a file too large for the page is not fetched', () async {
      final big = FileEntry(
        'big.apk',
        maxDownloadBytes + 1,
        const Digest('sha256', ''),
      );
      await expectLater(
        fetchFile(Depot(depot), big),
        throwsA(
          isA<DownloadFault>().having(
            (f) => f.message,
            'message',
            contains('Deliver it to the share'),
          ),
        ),
      );
      expect(depot.gets, isEmpty);
    });
  });

  group('downloads', () {
    test('a file checked is saved under its name, as an APK', () async {
      final saved = <(String, Uint8List, String)>[];
      final d = Downloads(save: (n, b, t) => saved.add((n, b, t)));
      final file = entry('hello.apk', apk);
      var notified = 0;
      d.addListener(() => notified++);
      expect(await d.start(Depot(home()), file), isTrue);
      expect(saved.single.$1, 'hello.apk');
      expect(saved.single.$2, apk);
      expect(saved.single.$3, 'application/vnd.android.package-archive');
      final state = d.of(file)!;
      expect([state.saved, state.running, state.error], [true, false, null]);
      expect(state.got, apk.length);
      expect(notified, greaterThan(2), reason: 'progress as it came');
    });

    test('a file that fails its digest is not saved, and says why', () async {
      final depot = home();
      final file = entry('hello.apk', apk);
      depot.blobs[file.digest.hex] = Uint8List(apk.length);
      final saved = <String>[];
      final d = Downloads(save: (n, _, _) => saved.add(n));
      expect(await d.start(Depot(depot), file), isFalse);
      expect(saved, isEmpty);
      expect(d.of(file)!.error, contains('does not match its digest'));
      expect(d.of(file)!.saved, isFalse);
    });
  });

  group('on screen', () {
    Future<(Front, List<String>)> open(WidgetTester tester) async {
      final saved = <String>[];
      final front = Front();
      front.downloads.save = (n, b, t) => saved.add('$n ${b.length} $t');
      await tester.runAsync(() => front.openOn(Depot(home())));
      await tester.pumpWidget(KuriPub(front: front));
      return (front, saved);
    }

    Future<void> tap(WidgetTester tester, Finder f) async {
      await tester.tap(f);
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pumpAndSettle();
    }

    testWidgets('an app\'s version shows its facts and downloads its file', (
      tester,
    ) async {
      final (_, saved) = await open(tester);
      await tap(tester, find.text('app.android  1'));
      await tap(tester, find.text('hello'));
      await tap(tester, find.text('1.0'));
      for (final MapEntry(:key, :value) in androidMeta.entries) {
        expect(find.text(key), findsOneWidget);
        expect(find.text(value), findsOneWidget);
      }
      expect(find.text('hello.apk'), findsOneWidget);
      final button = find.widgetWithText(FilledButton, 'Download');
      expect(button, findsOneWidget);
      await tester.ensureVisible(button);
      await tap(tester, button);
      expect(saved, [
        'hello.apk ${apk.length} application/vnd.android.package-archive',
      ]);
      expect(find.text('Downloaded and checked: hello.apk'), findsOneWidget);
    });

    testWidgets('a mod\'s version offers no download', (tester) async {
      await open(tester);
      await tap(tester, find.text('mod.bg3  1'));
      await tap(tester, find.text('Camera'));
      await tap(tester, find.text('1.0'));
      expect(find.text('Camera.pak'), findsOneWidget);
      expect(find.text('Download'), findsNothing);
    });

    testWidgets('a download that fails says why on screen', (tester) async {
      final depot = home();
      depot.blobs[MemoryDepot.hexOf(apk)] = Uint8List(apk.length);
      final saved = <String>[];
      final front = Front();
      front.downloads.save = (n, _, _) => saved.add(n);
      await tester.runAsync(() => front.openOn(Depot(depot)));
      await tester.pumpWidget(KuriPub(front: front));
      await tap(tester, find.text('app.android  1'));
      await tap(tester, find.text('hello'));
      await tap(tester, find.text('1.0'));
      final button = find.widgetWithText(FilledButton, 'Download');
      await tester.ensureVisible(button);
      await tap(tester, button);
      expect(saved, isEmpty);
      expect(find.textContaining('does not match its digest'), findsOneWidget);
    });

    testWidgets('on a phone, the patch tab\'s Apps download it too', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(400, 800);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      SharedPreferences.setMockInitialValues({});
      final saved = <String>[];
      final front = Front();
      front.downloads.save = (n, b, _) => saved.add('$n ${b.length}');
      await tester.runAsync(() => front.openOn(Depot(home())));
      late Shelf shelf;
      await tester.pumpWidget(
        KuriPub(
          front: front,
          shelfFor: (d) => shelf = Shelf(
            d,
            fetch: (_, _) async => const Fetched(404, ''),
            openKeys: NexusKey.open,
          ),
          hooks: PatchHooks(openLink: (_) {}, pickArchive: () async => null),
        ),
      );
      await tap(tester, find.text('Patch'));
      await tester.runAsync(() async {
        final until = DateTime.now().add(const Duration(seconds: 10));
        while ((shelf.loading || shelf.items.isEmpty) &&
            DateTime.now().isBefore(until)) {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        }
      });
      expect(shelf.items, isNotEmpty, reason: 'the app is on the shelf');
      await tester.pumpAndSettle();
      await tap(tester, find.text('Apps').first);
      await tap(tester, find.text('hello').first);
      expect(find.text('arm64-v8a'), findsOneWidget);
      final button = find.widgetWithText(FilledButton, 'Download');
      await tester.ensureVisible(button);
      await tap(tester, button);
      expect(saved, ['hello.apk ${apk.length}']);
      expect(tester.takeException(), isNull);
    });
  });
}

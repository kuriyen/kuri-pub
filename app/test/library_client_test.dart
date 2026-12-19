// The front end's client of app `pub-library` (lib/library_client.dart):
// each call asks with the arguments the contract names
// (crates/kuri-pub/src/library.rs), each reply reads as the bridge meant,
// and each refusal is told to a person in words.

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/library_client.dart';

import 'fake_client.dart';
import 'fake_library.dart';

void main() {
  late FakeLibrary bridge;
  late LibraryClient library;

  setUp(() {
    bridge = FakeLibrary();
    library = LibraryClient(bridge);
  });

  test('libraries', () async {
    final all = await library.libraries();
    expect([for (final l in all) '${l.id}:${l.name}'], ['1:Comics', '2:Scans']);
    expect(bridge.asked.single.args, <Object?, Object?>{});
  });

  test('series come a page at a time, and say when more follow', () async {
    final first = await library.series();
    expect([for (final s in first.items) s.name], ['Akira', 'Bone']);
    expect(first.more, isTrue);
    expect(bridge.asked.last.args, <Object?, Object?>{}, reason: 'none unsaid');

    final next = await library.series(page: 2, perPage: 2);
    expect([for (final s in next.items) s.name], ['Codex']);
    expect(next.more, isFalse);
    expect(next.items.single.format, Format.pdf);
    expect(bridge.asked.last.args, {'page': 2, 'per_page': 2});

    final one = await library.series(library: 2);
    expect([for (final s in one.items) s.library], [2]);
    expect(bridge.asked.last.args, {'library': 2});
  });

  test('a collection\'s series, a page at a time', () async {
    final all = await library.collections();
    expect(
      [for (final c in all) '${c.id}:${c.title}:${c.count}'],
      ['7:Classics:2'],
    );
    final page = await library.series(collection: 7, page: 1);
    expect([for (final s in page.items) s.name], ['Akira', 'Codex']);
    expect(bridge.asked.last.args, {'collection': 7, 'page': 1});
  });

  test('a search finds series by their names, and says nothing of their '
      'pages', () async {
    final found = await library.search('o');
    expect([for (final s in found) s.name], ['Bone', 'Codex']);
    expect(found.last.library, 2);
    expect(found.last.format, Format.pdf);
    expect(found.last.pages, 0);
    expect(bridge.asked.last.args, {'query': 'o'});
  });

  test('what the person wants to read: a page of it, and putting a series '
      'on it and off', () async {
    expect([for (final s in (await library.wantToRead()).items) s.id], [11]);
    expect(bridge.asked.last.args, <Object?, Object?>{});
    await library.want(10, true);
    expect(bridge.asked.last.args, {'series': 10, 'want': true});
    final page = await library.wantToRead(page: 1, perPage: 2);
    expect([for (final s in page.items) s.id], [11, 10]);
    expect(bridge.asked.last.args, {'page': 1, 'per_page': 2});
    await library.want(11, false);
    expect([for (final s in (await library.wantToRead()).items) s.id], [10]);
  });

  test('whether one series is on what the person wants to read', () async {
    expect(await library.wanted(11), isTrue);
    expect(bridge.asked.last.args, {'series': 11});
    expect(await library.wanted(10), isFalse);
    await expectLater(
      library.wanted(99),
      throwsA(isA<DepotFault>().having((f) => f.code, 'code', 'not_found')),
    );
  });

  test('reading lists, a page at a time, and a list\'s chapters in its '
      'order', () async {
    final first = await library.readingLists();
    expect([for (final l in first.items) l.title], ['Start here', 'Later']);
    expect(first.items.first.count, 2);
    expect(first.more, isTrue);
    final next = await library.readingLists(page: 2);
    expect([for (final l in next.items) l.id], [32]);
    expect(next.more, isFalse);
    expect(bridge.asked.last.args, {'page': 2});

    final items = await library.readingList(30);
    expect(bridge.asked.last.args, {'list': 30});
    expect(
      [for (final i in items) '${i.seriesName}/${i.chapter}'],
      ['Akira/1001', 'Bone/1101'],
    );
    expect(items.first.series, 10);
    expect(items.first.title, 'Two');
    expect(items.first.pages, 3);
    expect(items.last.format, Format.epub);
  });

  test('a series\' volumes, their chapters in order', () async {
    final vs = await library.volumes(10);
    expect(vs.single.name, '1');
    expect([for (final c in vs.single.chapters) c.title], ['One', 'Two']);
    expect(vs.single.chapters.first.pages, 3);
    expect(bridge.asked.single.args, {'series': 10});
  });

  test('a format this front does not know is other, and only images and '
      'PDFs are read here', () {
    expect(Format.parse('images'), Format.images);
    expect(Format.parse('pdf'), Format.pdf);
    expect(Format.parse('epub'), Format.epub);
    expect(Format.parse('audio'), Format.other);
    expect(
      [
        for (final f in Format.values)
          if (f.readable) f,
      ],
      [Format.images, Format.pdf],
    );
  });

  test('progress, kept, and where a series goes on', () async {
    expect(await library.progress(1001), const Progress(1001, 1));
    await library.setProgress(const Progress(1000, 2));
    expect(bridge.asked.last.method, 'set_progress');
    expect(bridge.asked.last.args, {'chapter': 1000, 'page': 2});
    expect(bridge.progress[1000], 2);

    final at = await library.continueAt(10);
    expect(at.id, 1001);
    expect(at.title, 'Two');
    expect(bridge.asked.last.args, {'series': 10});
  });

  test('a page is the stream\'s bytes, read to its end', () async {
    final image = await library.page(1000, 2);
    expect(image, onePixel);
    expect(bridge.asked.single.method, 'page');
    expect(bridge.asked.single.args, {'chapter': 1000, 'page': 2});
  });

  test('a refusal is the bridge\'s code, on the open as on a call', () async {
    await expectLater(
      library.page(1000, 3),
      throwsA(isA<DepotFault>().having((f) => f.code, 'code', 'bad_range')),
    );
    bridge.fails['volumes'] = fault('no_person', 'no one');
    await expectLater(
      library.volumes(10),
      throwsA(isA<DepotFault>().having((f) => f.detail, 'detail', 'no one')),
    );
  });

  test('a page whose stream ends with nothing is not a page', () async {
    final stream = FakeStream(Uint8List(0));
    final empty = FakeClient({}, streams: {'page': stream});
    await expectLater(LibraryClient(empty).page(1, 0), throwsStateError);
    expect(stream.disposed, 1, reason: 'the stream is closed');
  });

  test('a page\'s stream is closed once read to its end', () async {
    final stream = FakeStream(onePixel, chunk: 16);
    final client = FakeClient({}, streams: {'page': stream});
    expect(await LibraryClient(client).page(1, 0), onePixel);
    expect(stream.disposed, 1);
  });

  test('a page\'s stream that breaks is closed too', () async {
    final stream = FakeStream(onePixel, chunk: 16, breaksAfter: 16);
    final client = FakeClient({}, streams: {'page': stream});
    await expectLater(
      LibraryClient(client).page(1, 0),
      throwsA(isA<LinkError>()),
    );
    expect(stream.disposed, 1);
  });

  test('a library not reached is reached again at the next request', () async {
    var tries = 0;
    final late = LibraryClient.reaching(() async {
      if (++tries == 1) throw const LinkError(message: 'no way through');
      return bridge;
    });
    await expectLater(late.libraries(), throwsA(isA<LinkError>()));
    expect(await late.libraries(), hasLength(2));
    await late.volumes(10);
    expect(tries, 2, reason: 'reached once it was');
  });

  test('each refusal is told in words', () {
    expect(
      libraryTrouble(DepotFault.parse('no_person: device abc')),
      startsWith('This device isn\'t paired for a person yet.'),
    );
    expect(
      libraryTrouble(DepotFault.parse('not_found: chapter 9')),
      'Not found, or not yours to read.',
    );
    for (final other in [
      DepotFault.parse('storage: kavita said 500'),
      const LinkError(message: 'no way through'),
      StateError('broken'),
    ]) {
      expect(libraryTrouble(other), 'The library can\'t be reached right now.');
    }
    expect(
      libraryTrouble(const LinkError(fault: FaultCode.denied, message: 'no')),
      'This page\'s pairing does not include the library.',
    );
  });
}

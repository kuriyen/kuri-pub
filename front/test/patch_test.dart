// The patch tab: the shelf by game, where each item came from on Nexus,
// whether Nexus has a newer file, the person's key going only to Nexus, and
// publishing a downloaded archive as the next version, lists following.

import 'dart:async';
import 'dart:convert';
import 'dart:io' show Process;
import 'dart:typed_data';

import 'package:archive/archive.dart';
import 'package:flutter/material.dart' show Dialog, Size, TextField;
import 'package:flutter/services.dart' show SystemChannels;
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/main.dart';
import 'package:kuri_pub_front/nexus.dart';
import 'package:kuri_pub_front/patch.dart';
import 'package:kuri_pub_front/shelf.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'memory_depot.dart';

Uint8List bytes(String s) => Uint8List.fromList(utf8.encode(s));

Map<String, String> nexusMeta(int mod, {int? file}) => {
  'source.url': 'https://www.nexusmods.com/baldursgate3/mods/$mod',
  'nexus.game': 'baldursgate3',
  'nexus.mod': '$mod',
  'nexus.file': ?file?.toString(),
};

/// Two mods, one patch, a list of the mods with BG3 Mod Manager's archive,
/// and an app.
MemoryDepot home() => MemoryDepot()
  ..add(
    {
      'kind': 'mod.bg3',
      'name': 'Camera',
      'version': '1.0',
      'meta': nexusMeta(100, file: 500),
    },
    files: {'Camera.pak': bytes('camera 1.0')},
  )
  ..add(
    {
      'kind': 'mod.bg3',
      'name': 'Tooltips',
      'version': '1.3.0',
      'meta': nexusMeta(200),
    },
    files: {'Tooltips.pak': bytes('tooltips 1.3.0')},
  )
  ..add(
    {
      'kind': 'bin.bg3',
      'name': 'Loader',
      'version': '1',
      'meta': {'root': 'game', ...nexusMeta(300)},
    },
    files: {'bin/DWrite.dll': bytes('loader')},
  )
  ..add({
    'kind': 'mod.bg3',
    'name': 'My BG3',
    'version': '1',
    'deps': [
      {'kind': 'mod.bg3', 'name': 'Tooltips', 'req': '1.3.0'},
      {'kind': 'mod.bg3', 'name': 'Camera', 'req': '1.0'},
    ],
  }, channel: 'stable')
  ..add(
    {'kind': 'bg3mm', 'name': 'My BG3', 'version': '1'},
    files: {'My BG3.zip': bytes('zip')},
  )
  ..add(
    {'kind': 'app', 'name': 'kuri-pub', 'version': '7'},
    files: {'index.html': bytes('<html>')},
  );

/// Nexus as its API answers, keeping every request.
class FakeNexus {
  final List<(Uri, Map<String, String>)> asked = [];

  Map<String, Object> routes = {
    '/v1/users/validate.json': {'name': 'someone', 'is_premium': false},
    '/v1/games/baldursgate3/mods/100.json': {
      'name': 'Camera',
      'summary': 'A camera.',
      'version': '1.1',
      'author': 'A',
      'picture_url':
          'https://staticdelivery.nexusmods.com/mods/3474/images/100/a.png',
    },
    '/v1/games/baldursgate3/mods/100/files.json': {
      'files': [
        {
          'file_id': 500,
          'name': 'Camera',
          'version': '1.0',
          'category_name': 'OLD_VERSION',
          'uploaded_timestamp': 1700000000,
          'file_name': 'Camera-100-1-0.zip',
          'size_kb': 10,
        },
        {
          'file_id': 640,
          'name': 'Camera',
          'version': '1.1',
          'category_name': 'MAIN',
          'uploaded_timestamp': 1790000000,
          'file_name': 'Camera-100-1-1.zip',
          'size_kb': 12,
        },
        {
          'file_id': 650,
          'name': 'Camera extras',
          'version': '1.1',
          'category_name': 'OPTIONAL',
          'uploaded_timestamp': 1790000001,
          'file_name': 'Extras.zip',
          'size_kb': 1,
        },
      ],
    },
    '/v1/games/baldursgate3/mods/200.json': {
      'name': 'Tooltips',
      'summary': '',
      'version': '1.4.0',
      'author': 'B',
    },
    '/v1/games/baldursgate3/mods/200/files.json': {
      'files': [
        {
          'file_id': 900,
          'name': 'Tooltips',
          'version': '1.4.0',
          'category_name': 'MAIN',
          'uploaded_timestamp': 1790000000,
          'file_name': 'Tooltips.zip',
          'size_kb': 3,
        },
      ],
    },
  };

  /// What a request waits on before it is answered, if anything.
  Future<void>? Function(Uri url) hold = (_) => null;

  Future<Fetched> call(Uri url, Map<String, String> headers) async {
    asked.add((url, headers));
    await hold(url);
    if (headers['apikey'] != 'good-key') return const Fetched(401, '{}');
    final r = routes[url.path];
    return r == null ? const Fetched(404, '{}') : Fetched(200, jsonEncode(r));
  }
}

Future<(Shelf, MemoryDepot, FakeNexus)> opened({
  Map<String, Object> kept = const {},
}) async {
  SharedPreferences.setMockInitialValues(kept);
  final depot = home(), nexus = FakeNexus();
  final shelf = Shelf(Depot(depot), fetch: nexus.call, openKeys: NexusKey.open);
  await shelf.load();
  return (shelf, depot, nexus);
}

PickedArchive zip(Map<String, Object> files) {
  final a = Archive();
  for (final MapEntry(:key, :value) in files.entries) {
    a.addFile(
      ArchiveFile.bytes(
        key,
        value is String ? utf8.encode(value) : value as List<int>,
      ),
    );
  }
  return PickedArchive.bytes('download.zip', ZipEncoder().encodeBytes(a));
}

/// What a POSIX shell makes of `command`'s arguments after the program.
Future<List<String>> shellArgs(String command) async {
  final r = await Process.run('/bin/sh', [
    '-c',
    'set -- ${command.substring(command.indexOf(' ') + 1)}; '
        'printf "%s\\0" "\$@"',
  ]);
  expect(r.exitCode, 0, reason: '${r.stderr}');
  final out = r.stdout as String;
  return out.substring(0, out.length - 1).split('\x00');
}

void main() {
  group('Nexus', () {
    test('an answer of another shape is Nexus\'s error, not a crash', () async {
      final answers = {
        '/v1/users/validate.json': '{"name": 7}',
        '/v1/games/bg3/mods/1.json': '[]',
        '/v1/games/bg3/mods/1/files.json': '{"files": [{"file_id": "x"}]}',
      };
      final nexus = Nexus(
        (url, _) async => Fetched(200, answers[url.path]!),
        'key',
      );
      final shaped = throwsA(
        isA<NexusError>().having(
          (e) => e.message,
          'message',
          contains('shape'),
        ),
      );
      await expectLater(nexus.validate(), shaped);
      await expectLater(nexus.mod('bg3', 1), shaped);
      await expectLater(nexus.files('bg3', 1), shaped);
    });

    test('a ref is read from meta, and refused in a shape no address holds', () {
      final r = NexusRef.of(nexusMeta(100, file: 500))!;
      expect((r.game, r.mod, r.file), ('baldursgate3', 100, 500));
      expect(
        r.files(file: 640).toString(),
        'https://www.nexusmods.com/baldursgate3/mods/100?tab=files&file_id=640',
      );
      expect(NexusRef.of({'nexus.game': '../x', 'nexus.mod': '1'}), isNull);
      expect(NexusRef.of({'nexus.game': 'bg3', 'nexus.mod': '1/2'}), isNull);
      expect(NexusRef.of({'source.url': 'https://example.org'}), isNull);
      expect(
        NexusRef.of({
          'nexus.game': 'bg3',
          'nexus.mod': '1',
          'nexus.file': 'x',
        })!.file,
        isNull,
      );
    });

    NexusFile file(int id, String category, {String version = '2'}) =>
        NexusFile(
          id: id,
          name: 'f',
          version: version,
          category: category,
          uploaded: DateTime.utc(2026),
          fileName: 'f.zip',
          sizeKb: 1,
        );
    const mod = NexusMod(name: 'm', summary: '', version: '2.0', author: '');

    test('a main file with a greater id than nexus.file is an update', () {
      final c = checkUpdate(
        ref: const NexusRef('g', 1, 10),
        depotVersion: '1.0',
        mod: mod,
        files: [
          file(10, 'OLD_VERSION'),
          file(12, 'OPTIONAL'),
          file(11, 'MAIN'),
        ],
      );
      expect(c.state, UpdateState.update);
      expect([for (final f in c.newer) f.id], [11]);
    });

    test('no newer main file is current, whatever the version texts say', () {
      final c = checkUpdate(
        ref: const NexusRef('g', 1, 11),
        depotVersion: 'whatever',
        mod: mod,
        files: [
          file(10, 'OLD_VERSION'),
          file(11, 'MAIN'),
          file(12, 'OPTIONAL'),
        ],
      );
      expect(c.state, UpdateState.current);
    });

    test(
      'without nexus.file the version texts decide, and say it is unsure',
      () {
        final differ = checkUpdate(
          ref: const NexusRef('g', 1, null),
          depotVersion: '1.0',
          mod: mod,
          files: [file(11, 'MAIN')],
        );
        expect(differ.state, UpdateState.maybe);
        expect(differ.note, contains('version text only'));
        final same = checkUpdate(
          ref: const NexusRef('g', 1, null),
          depotVersion: '2.0',
          mod: mod,
          files: [file(11, 'MAIN')],
        );
        expect(same.state, UpdateState.current);
        expect(same.note, contains('version text only'));
      },
    );
  });

  group('the shelf', () {
    test('groups by game and section; a manager kind is no item', () async {
      final (shelf, _, _) = await opened();
      expect(shelf.games, {'bg3': 4, 'app': 1});
      expect(shelf.game, 'bg3');
      final s = shelf.sections('bg3');
      expect(s.keys, [Section.lists, Section.mods, Section.patches]);
      expect(
        [for (final i in s[Section.mods]!) i.name],
        ['Camera', 'Tooltips'],
      );
      final list = s[Section.lists]!.single;
      expect(list.version, '1', reason: 'the stable channel\'s');
      expect(
        [for (final (d, i) in shelf.members(list)) '${d.name}@${i?.version}'],
        ['Tooltips@1.3.0', 'Camera@1.0'],
        reason: 'load order is the list\'s order',
      );
      expect(shelf.managerKindFor(list), 'bg3mm');
      expect(gameTitle('bg3'), 'Baldur\'s Gate 3');
    });

    test('without a key, Nexus is never asked', () async {
      final (shelf, _, nexus) = await opened();
      expect(shelf.nexus, isNull);
      expect(nexus.asked, isEmpty);
      expect(await shelf.checkFor(shelf.find('mod.bg3', 'Camera')!), isNull);
      expect(nexus.asked, isEmpty);
    });

    test('a key Nexus refuses is not kept', () async {
      final (shelf, _, nexus) = await opened();
      await expectLater(shelf.setKey('bad-key'), throwsA(isA<NexusError>()));
      expect(shelf.nexus, isNull);
      expect(
        (await SharedPreferences.getInstance()).getString('kuri-pub.nexus-key'),
        isNull,
      );
      expect(nexus.asked.single.$1.host, nexusApi);
    });

    test('the key is kept, and goes to Nexus\'s API host only', () async {
      final (shelf, _, nexus) = await opened();
      await shelf.setKey(' good-key ');
      expect(shelf.user!.name, 'someone');
      expect(
        (await SharedPreferences.getInstance()).getString('kuri-pub.nexus-key'),
        'good-key',
      );
      final camera = shelf.find('mod.bg3', 'Camera')!;
      final check = (await shelf.checkFor(camera))!;
      expect(check.state, UpdateState.update);
      expect([for (final f in check.newer) f.id], [640]);
      expect(camera.mod!.picture!.host, 'staticdelivery.nexusmods.com');
      final tooltips = (await shelf.checkFor(
        shelf.find('mod.bg3', 'Tooltips')!,
      ))!;
      expect(tooltips.state, UpdateState.maybe, reason: 'no nexus.file');
      for (final (url, headers) in nexus.asked) {
        expect(url.scheme, 'https');
        expect(url.host, nexusApi);
        expect(headers['apikey'], 'good-key');
      }
    });

    test('a kept key is read on load, and pictures are fetched', () async {
      final (shelf, _, nexus) = await opened(
        kept: {'kuri-pub.nexus-key': 'good-key'},
      );
      await pumpEventQueue();
      expect(shelf.nexus, isNotNull);
      expect(shelf.find('mod.bg3', 'Camera')!.mod!.name, 'Camera');
      expect(nexus.asked, isNotEmpty);
    });

    test(
      'a downloaded archive becomes the next version, and the list follows',
      () async {
        final (shelf, depot, _) = await opened(
          kept: {'kuri-pub.nexus-key': 'good-key'},
        );
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final check = (await shelf.checkFor(camera))!;
        final archive = zip({
          'Camera/Camera.pak': 'camera 1.1',
          'Camera/info.json': '{}',
        });
        final p = await shelf.publishArchive(
          camera,
          archive,
          version: check.newer.first.version,
          file: check.newer.first,
        );
        expect(p.previous, '1.0');
        expect(camera.version, '1.1');
        final m = camera.manifest;
        expect([for (final f in m.files) f.path], ['Camera.pak']);
        expect(m.files.single.size, 'camera 1.1'.length);
        expect(m.meta['nexus.file'], '640');
        expect(m.meta['source.url'], contains('/mods/100'));
        expect(depot.blobs[MemoryDepot.hexOf(bytes('camera 1.1'))], isNotNull);

        final list = shelf.find('mod.bg3', 'My BG3')!;
        expect(p.lists, [list]);
        await shelf.bumpList(list, p);
        expect(list.version, '2');
        expect(
          [for (final d in list.manifest.deps) '${d.name}@${d.req}'],
          ['Tooltips@1.3.0', 'Camera@1.1'],
        );
        expect(depot.channels['mod.bg3']!['My BG3']!['stable'], ('2', 2));
        expect(
          shelf.managerKindFor(list),
          isNull,
          reason: 'BG3 Mod Manager\'s archive of 2 is made at home',
        );
        expect(
          await shelf.checkFor(camera).then((c) => c!.state),
          UpdateState.current,
        );
      },
    );

    test('an archive without a file not from Nexus drops nexus.file', () async {
      final (shelf, _, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      await shelf.publishArchive(
        camera,
        zip({'CAMERA.PAK': 'camera mine'}),
        version: '1.0-mine',
      );
      expect(camera.manifest.meta.containsKey('nexus.file'), isFalse);
      expect(camera.manifest.files.single.path, 'Camera.pak');
    });

    test('a path the archive holds twice is not guessed between', () async {
      final (shelf, depot, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      // Two entries that name one path once read: the zip keeps both.
      await expectLater(
        shelf.publishArchive(
          camera,
          zip({'Camera.pak': 'one', './Camera.pak': 'two'}),
          version: '2',
        ),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            allOf(contains('Camera.pak, ./Camera.pak'), contains('not clear')),
          ),
        ),
      );
      expect(depot.published, isEmpty);
    });

    test(
      'an archive that lacks a file, or a version taken, is refused',
      () async {
        final (shelf, depot, _) = await opened();
        final camera = shelf.find('mod.bg3', 'Camera')!;
        await expectLater(
          shelf.publishArchive(camera, zip({'Other.pak': 'x'}), version: '2'),
          throwsA(
            isA<StateError>().having(
              (e) => e.message,
              'message',
              contains('lacks Camera.pak'),
            ),
          ),
        );
        await expectLater(
          shelf.publishArchive(
            camera,
            zip({'Camera.pak': 'x'}),
            version: '1.0',
          ),
          throwsA(isA<StateError>()),
        );
        await expectLater(
          shelf.publishArchive(
            camera,
            PickedArchive.bytes('Camera.7z', bytes('7z..')),
            version: '2',
          ),
          throwsA(
            isA<PublishFromHome>().having(
              (e) => e.command,
              'command',
              startsWith("kuri-pub-upload STATE 'mod.bg3' 'Camera' '2' DIR"),
            ),
          ),
        );
        await expectLater(
          shelf.publishArchive(
            camera,
            zip({'Camera.pak': 'x'}),
            version: 'a/b',
          ),
          throwsA(isA<ArgumentError>()),
        );
        expect(depot.published, isEmpty);
      },
    );

    test('a pairing that cannot publish says how to, from home', () async {
      final (shelf, depot, _) = await opened();
      depot.denied = {'has', 'put', 'publish'};
      final camera = shelf.find('mod.bg3', 'Camera')!;
      await expectLater(
        shelf.publishArchive(camera, zip({'Camera.pak': 'x'}), version: '2'),
        throwsA(
          isA<PublishFromHome>().having(
            (e) => e.command,
            'command',
            allOf(
              startsWith(
                'kuri-pub-upload STATE \'mod.bg3\' \'Camera\' \'2\' DIR',
              ),
              contains('--meta \'nexus.mod\' \'100\''),
              isNot(contains('nexus.file')),
            ),
          ),
        ),
      );
      expect(camera.version, '1.0');
    });

    test(
      'a list whose channel move failed resumes, not publishes again',
      () async {
        final (shelf, depot, _) = await opened();
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final p = await shelf.publishArchive(
          camera,
          zip({'Camera.pak': 'camera 1.1'}),
          version: '1.1',
        );
        final list = shelf.find('mod.bg3', 'My BG3')!;
        depot.failOnce = {'set_channel'};
        await expectLater(shelf.bumpList(list, p), throwsA(isA<DepotFault>()));
        expect(list.version, '1', reason: 'stable has not moved yet');
        expect(depot.versions['mod.bg3']!['My BG3']!.length, 2);
        depot.asked.clear();
        await shelf.bumpList(list, p);
        expect(depot.asked, isNot(contains('publish')));
        expect(depot.versions['mod.bg3']!['My BG3']!.length, 2);
        expect(depot.channels['mod.bg3']!['My BG3']!['stable'], ('2', 2));
        expect(list.version, '2');
      },
    );

    test(
      'a key forgotten while a mod is asked for is not sent again',
      () async {
        final (shelf, _, nexus) = await opened();
        // A client that has asked nothing yet, so the mod is asked of Nexus.
        shelf.nexus = Nexus(nexus.call, 'good-key');
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final gate = Completer<void>();
        nexus.hold = (url) =>
            url.path.endsWith('/mods/100.json') ? gate.future : null;
        final check = shelf.checkFor(camera);
        await pumpEventQueue();
        await shelf.setKey(null);
        gate.complete();
        expect(await check, isNull);
        expect(
          [for (final (u, _) in nexus.asked) u.path],
          ['/v1/games/baldursgate3/mods/100.json'],
        );
      },
    );

    test('a list version with the same members but another target or meta '
        'is not taken for an earlier try', () async {
      final (shelf, depot, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      final p = await shelf.publishArchive(
        camera,
        zip({'Camera.pak': 'camera 1.1'}),
        version: '1.1',
      );
      const members = [
        {'kind': 'mod.bg3', 'name': 'Tooltips', 'req': '1.3.0'},
        {'kind': 'mod.bg3', 'name': 'Camera', 'req': '1.1'},
      ];
      depot
        ..add({
          'kind': 'mod.bg3',
          'name': 'My BG3',
          'version': '2',
          'deps': members,
          'target': {'os': 'windows', 'arch': 'x86_64'},
        })
        ..add({
          'kind': 'mod.bg3',
          'name': 'My BG3',
          'version': '3',
          'deps': members,
          'meta': {'note': 'another'},
        });
      final list = shelf.find('mod.bg3', 'My BG3')!;
      await shelf.bumpList(list, p);
      expect(depot.asked, contains('publish'));
      expect(depot.channels['mod.bg3']!['My BG3']!['stable']!.$1, '4');
      expect(list.manifest.target, isNull);
      expect(list.manifest.meta, isEmpty);
    });

    test(
      'a list published where channels cannot move says how to move them',
      () async {
        final (shelf, depot, _) = await opened();
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final p = await shelf.publishArchive(
          camera,
          zip({'Camera.pak': 'camera 1.1'}),
          version: '1.1',
        );
        final list = shelf.find('mod.bg3', 'My BG3')!;
        depot.denied = {'set_channel'};
        final refused = await shelf
            .bumpList(list, p)
            .then<PublishFromHome?>((_) => null)
            .catchError((Object e) => e as PublishFromHome);
        expect(depot.versions['mod.bg3']!['My BG3']!.length, 2);
        expect(depot.channels['mod.bg3']!['My BG3']!['stable']!.$1, '1');
        expect(refused!.why, startsWith('My BG3 2 is published'));
        expect(refused.command, startsWith('kuri-pub-channel STATE '));
        expect(refused.command, isNot(contains('kuri-pub-upload')));
        expect(await shellArgs(refused.command), [
          'STATE',
          'mod.bg3',
          'My BG3',
          'stable',
          '2',
          '--from',
          '1',
        ]);
        expect('$refused', isNot(contains('unpack')));
      },
    );

    test(
      'where channels cannot move, one moved since the page loaded is not named',
      () async {
        final (shelf, depot, _) = await opened();
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final p = await shelf.publishArchive(
          camera,
          zip({'Camera.pak': 'camera 1.1'}),
          version: '1.1',
        );
        final list = shelf.find('mod.bg3', 'My BG3')!;
        // The page saw beta at 1 too; someone has moved it on since.
        list.channels['beta'] = '1';
        depot.channels['mod.bg3']!['My BG3']!['beta'] = ('9', 7);
        depot.denied = {'set_channel'};
        final refused = await shelf
            .bumpList(list, p)
            .then<PublishFromHome?>((_) => null)
            .catchError((Object e) => e as PublishFromHome);
        expect(depot.channels['mod.bg3']!['My BG3']!['beta'], ('9', 7));
        expect(refused!.command.split('\n'), hasLength(1));
        expect(refused.command, isNot(contains('beta')));
        expect(await shellArgs(refused.command), [
          'STATE',
          'mod.bg3',
          'My BG3',
          'stable',
          '2',
          '--from',
          '1',
        ]);
      },
    );

    test('a list\'s command from home quotes every argument', () async {
      SharedPreferences.setMockInitialValues({});
      final name = 'Better Hotbar 2 (Vova\'s Edition)';
      final depot = MemoryDepot()
        ..add(
          {'kind': 'mod.bg3', 'name': name, 'version': '2.0.0.34'},
          files: {'BetterHotbar2.pak': bytes('a')},
        )
        ..add({
          'kind': 'mod.bg3',
          'name': 'Mine',
          'version': '1',
          'deps': [
            {'kind': 'mod.bg3', 'name': name, 'req': '2.0.0.34'},
          ],
        });
      final shelf = Shelf(
        Depot(depot),
        fetch: FakeNexus().call,
        openKeys: NexusKey.open,
      );
      await shelf.load();
      final hotbar = shelf.find('mod.bg3', name)!;
      final p = await shelf.publishArchive(
        hotbar,
        zip({'BetterHotbar2.pak': 'b'}),
        version: '2.0.0.35',
      );
      depot.denied = {'publish'};
      final refused = await shelf
          .bumpList(shelf.find('mod.bg3', 'Mine')!, p)
          .then<PublishFromHome?>((_) => null)
          .catchError((Object e) => e as PublishFromHome);
      expect(await shellArgs(refused!.command), [
        'STATE',
        'mod.bg3',
        'Mine',
        '2',
        '--dep',
        'mod.bg3',
        name,
        '2.0.0.35',
      ]);
      final single = await shellArgs(
        Shelf.uploadCommand(
          'mod.bg3',
          name,
          '1',
          meta: {'source.url': 'https://x/?a=1&b=\$HOME'},
        ),
      );
      expect(single, [
        'STATE',
        'mod.bg3',
        name,
        '1',
        'DIR',
        '--meta',
        'source.url',
        'https://x/?a=1&b=\$HOME',
      ]);
    });

    test('a file too large is refused unread, a bomb as it unpacks', () async {
      final (shelf, depot, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      final puts = depot.asked.where((m) => m == 'put').length;
      var read = false;
      await expectLater(
        shelf.publishArchive(
          camera,
          PickedArchive('huge.zip', maxArchiveBytes + 1, () async {
            read = true;
            return Uint8List(0);
          }),
          version: '2',
        ),
        throwsA(
          isA<PublishFromHome>().having(
            (e) => e.why,
            'why',
            contains('up to 512.0 MiB'),
          ),
        ),
      );
      expect(read, isFalse);
      shelf.takenLimit = 1 << 20;
      await expectLater(
        shelf.publishArchive(
          camera,
          zip({'Camera.pak': Uint8List(8 << 20)}),
          version: '2',
        ),
        throwsA(
          isA<PublishFromHome>().having(
            (e) => e.why,
            'why',
            contains('unpacks to more than'),
          ),
        ),
      );
      expect(
        depot.asked.where((m) => m == 'put'),
        hasLength(puts),
        reason: 'nothing uploaded past the probe on load',
      );
    });

    test('a path is taken exactly, or from exactly one folder', () async {
      final (shelf, _, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      await expectLater(
        shelf.publishArchive(
          camera,
          zip({'VR/Camera.pak': 'vr', 'Desktop/Camera.pak': 'desktop'}),
          version: '2',
        ),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            allOf(contains('VR/Camera.pak'), contains('Desktop/Camera.pak')),
          ),
        ),
      );
      await shelf.publishArchive(
        camera,
        zip({'Old/Camera.pak': 'the old one', 'Camera.pak': 'top'}),
        version: '2',
      );
      expect(camera.manifest.files.single.size, 'top'.length);
    });

    test('a name on a channel stays there after a publish', () async {
      final (shelf, _, _) = await opened();
      final list = shelf.find('mod.bg3', 'My BG3')!;
      expect(list.channels['stable'], '1');
      final camera = shelf.find('mod.bg3', 'Camera')!;
      camera.channels['stable'] = '1.0';
      final p = await shelf.publishArchive(
        camera,
        zip({'Camera.pak': 'c'}),
        version: '1.1',
      );
      expect(p.version, '1.1');
      expect(camera.version, '1.0', reason: 'as a reload shows it');
    });

    test('forgetting the key stops what Nexus was still asked', () async {
      final (shelf, _, _) = await opened(
        kept: {'kuri-pub.nexus-key': 'good-key'},
      );
      await shelf.setKey(null);
      await pumpEventQueue();
      expect([for (final i in shelf.items) i.mod], everyElement(isNull));
    });

    test('a list delivers its manager archive, or its members', () async {
      final (shelf, depot, _) = await opened();
      final list = shelf.find('mod.bg3', 'My BG3')!;
      final managed = await shelf.deliverForManager(list);
      expect(managed.single.kind, 'bg3mm');
      final camera = await shelf.deliver(
        shelf.find('mod.bg3', 'Camera')!,
        Layout.tree,
      );
      expect(camera.single.dir, 'mod.bg3/Camera/1.0');
      expect(shelf.message, contains('Delivered'));
    });

    test('a pairing that may publish but not put cannot publish', () async {
      SharedPreferences.setMockInitialValues({});
      final depot = home()..denied = {'put'};
      final shelf = Shelf(
        Depot(depot),
        fetch: FakeNexus().call,
        openKeys: NexusKey.open,
      );
      await shelf.load();
      expect(shelf.mayPublish, isFalse);
    });

    test('a read-only pairing that holds has still cannot publish', () async {
      SharedPreferences.setMockInitialValues({});
      // front/README.md's read-only pairing: has, but no put or publish.
      final depot = home()..denied = {'put', 'publish', 'set_channel'};
      final shelf = Shelf(
        Depot(depot),
        fetch: FakeNexus().call,
        openKeys: NexusKey.open,
      );
      await shelf.load();
      expect(shelf.mayPublish, isFalse);
      expect(depot.published, isEmpty);
    });

    test(
      'a pairing that may publish is told so, and the probe records nothing',
      () async {
        SharedPreferences.setMockInitialValues({});
        final depot = home();
        final shelf = Shelf(
          Depot(depot),
          fetch: FakeNexus().call,
          openKeys: NexusKey.open,
        );
        await shelf.load();
        expect(shelf.mayPublish, isTrue);
        expect(depot.asked.where((m) => m == 'publish'), hasLength(1));
        expect(depot.published, isEmpty);
        expect(depot.blobs.keys, isNot(contains(startsWith('0000'))));
      },
    );

    test(
      'a pairing that cannot publish is known on load, and nothing is read',
      () async {
        SharedPreferences.setMockInitialValues({});
        final depot = home()..denied = {'has', 'put', 'publish', 'set_channel'};
        final shelf = Shelf(
          Depot(depot),
          fetch: FakeNexus().call,
          openKeys: NexusKey.open,
        );
        await shelf.load();
        expect(shelf.mayPublish, isFalse);
        expect(depot.asked.where((m) => m == 'has'), hasLength(1));

        final camera = shelf.find('mod.bg3', 'Camera')!;
        var read = false;
        // Larger than the page reads, so only the pairing can be the reason.
        final archive = PickedArchive('download.zip', 900 << 20, () async {
          read = true;
          return Uint8List(0);
        });
        final refused = await shelf
            .publishArchive(camera, archive, version: '1.1')
            .then<PublishFromHome?>((_) => null)
            .catchError((Object e) => e as PublishFromHome);
        expect(read, isFalse);
        expect(depot.published, isEmpty);
        expect(refused!.why, PublishFromHome.notGranted);
        expect(refused.files, ['Camera.pak']);
        final lines = refused.command.split(' &&\n');
        expect(lines, hasLength(3), reason: 'each step after the one before');
        expect(lines[0], startsWith('kuri-pub-upload '));
        expect(await shellArgs(lines[0]), [
          'STATE',
          'mod.bg3',
          'Camera',
          '1.1',
          'DIR',
          '--meta',
          'source.url',
          'https://www.nexusmods.com/baldursgate3/mods/100',
          '--meta',
          'nexus.game',
          'baldursgate3',
          '--meta',
          'nexus.mod',
          '100',
        ]);
        expect(lines[1], startsWith('kuri-pub-upload '));
        expect(await shellArgs(lines[1]), [
          'STATE',
          'mod.bg3',
          'My BG3',
          '2',
          '--dep',
          'mod.bg3',
          'Tooltips',
          '1.3.0',
          '--dep',
          'mod.bg3',
          'Camera',
          '1.1',
        ], reason: 'the list follows, in its order');
        expect(lines[2], startsWith('kuri-pub-channel '));
        expect(await shellArgs(lines[2]), [
          'STATE',
          'mod.bg3',
          'My BG3',
          'stable',
          '2',
          '--from',
          '1',
        ]);
      },
    );

    test('from home, a Nexus file is named, and a version not known is '
        'VERSION', () async {
      final (shelf, depot, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      expect(shelf.mayPublish, isTrue);
      final unknown = await shelf.fromHome(camera);
      expect(unknown.how, contains('VERSION is the new version'));
      expect(
        await shellArgs(unknown.command.split(' &&\n').first),
        containsAllInOrder(['Camera', 'VERSION', 'DIR']),
      );
      final file = NexusFile(
        id: 501,
        name: 'Camera',
        version: '1.2',
        category: 'MAIN',
        fileName: 'Camera-100-1-2.zip',
        sizeKb: 10,
        uploaded: DateTime.utc(2026, 12, 12),
      );
      final known = await shelf.fromHome(camera, version: '1.2', file: file);
      expect(known.how, contains('Camera-100-1-2.zip'));
      expect(known.how, isNot(contains('VERSION')));
      expect(
        known.command.split(' &&\n').first,
        contains("--meta 'nexus.file' '501'"),
      );
      // A list version an earlier try left is not named again.
      depot.add({
        'kind': 'mod.bg3',
        'name': 'My BG3',
        'version': '2',
        'deps': const <Object>[],
      });
      final again = await shelf.fromHome(camera, version: '1.2', file: file);
      expect(await shellArgs(again.command.split(' &&\n')[1]), contains('3'));
      expect(depot.published, isEmpty);
    });

    test('from home, a list whose versions cannot be read is a note, and the '
        'item\'s own upload still stands', () async {
      final (shelf, depot, _) = await opened();
      final camera = shelf.find('mod.bg3', 'Camera')!;
      depot.failWhen = (method, args) =>
          method == 'versions' && args['name'] == 'My BG3';
      final plan = await shelf.fromHome(camera, version: '1.2');
      expect(plan.command.split(' &&\n'), hasLength(1));
      expect(
        await shellArgs(plan.command),
        containsAllInOrder(['Camera', '1.2', 'DIR']),
      );
      expect(plan.notes.single, contains('My BG3 1 names Camera'));
      expect(plan.notes.single, contains('could not be read'));
    });

    test(
      'a channel that cannot be asked again is still named, --from guarding it',
      () async {
        final (shelf, depot, _) = await opened();
        final camera = shelf.find('mod.bg3', 'Camera')!;
        final p = await shelf.publishArchive(
          camera,
          zip({'Camera.pak': 'camera 1.1'}),
          version: '1.1',
        );
        final list = shelf.find('mod.bg3', 'My BG3')!;
        depot.denied = {'set_channel'};
        // Where a channel points is asked again after the move is refused;
        // that second asking fails.
        var rechecked = false;
        depot.failWhen = (method, args) {
          final again =
              method == 'manifest' &&
              args['channel'] != null &&
              depot.asked.contains('set_channel');
          if (again) rechecked = true;
          return again;
        };
        final refused = await shelf
            .bumpList(list, p)
            .then<PublishFromHome?>((_) => null)
            .catchError((Object e) => e as PublishFromHome);
        expect(rechecked, isTrue, reason: 'the channel was asked again');
        expect(refused!.why, startsWith('My BG3 2 is published'));
        expect(refused.command.split('\n'), hasLength(1));
        expect(await shellArgs(refused.command), [
          'STATE',
          'mod.bg3',
          'My BG3',
          'stable',
          '2',
          '--from',
          '1',
        ]);
      },
    );

    test('the next version of a list', () {
      expect(nextVersion('1'), '2');
      expect(nextVersion('2026.12.9'), '2026.12.10');
      expect(nextVersion('first'), 'first.1');
    });
  });

  testWidgets('the patch tab shows each game\'s shelf, and opens a list', (
    tester,
  ) async {
    // A desktop browser's window, so each shelf is laid out at once.
    tester.view.physicalSize = const Size(1400, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    SharedPreferences.setMockInitialValues({});
    final depot = home();
    final front = Front();
    final opened = <Uri>[];
    await tester.runAsync(() => front.openOn(Depot(depot)));
    late Shelf shelf;
    await tester.pumpWidget(
      KuriPub(
        front: front,
        shelfFor: (d) =>
            shelf = Shelf(d, fetch: FakeNexus().call, openKeys: NexusKey.open),
        hooks: PatchHooks(openLink: opened.add, pickArchive: () async => null),
      ),
    );
    await tester.tap(find.text('Patch'));
    await tester.pumpAndSettle();
    await tester.runAsync(() async {
      while (shelf.loading || shelf.items.isEmpty) {
        await Future<void>.delayed(const Duration(milliseconds: 10));
      }
    });
    await tester.pumpAndSettle();

    expect(find.text('Baldur\'s Gate 3'), findsOneWidget);
    expect(find.text('Apps'), findsOneWidget);
    expect(find.text('Lists'), findsOneWidget);
    expect(find.text('Mods'), findsOneWidget);
    expect(find.text('Patches'), findsOneWidget);
    expect(find.text('Camera'), findsWidgets);

    await tester.tap(find.text('My BG3'));
    await tester.pumpAndSettle();
    expect(
      find.descendant(
        of: find.byType(Dialog),
        matching: find.text('Load order'),
      ),
      findsOneWidget,
    );
    expect(find.text('Deliver for BG3 Mod Manager'), findsOneWidget);
    await tester.tap(find.text('Deliver each member'));
    await tester.runAsync(() => pumpEventQueue());
    await tester.pumpAndSettle();
    expect(depot.delivered, [
      'mod.bg3/Tooltips/1.3.0',
      'mod.bg3/Camera/1.0',
    ], reason: 'both members, at the versions the list pins, in its order');

    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Camera').first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Files on Nexus'));
    expect(
      opened.single.toString(),
      contains('/baldursgate3/mods/100?tab=files'),
    );
    expect(
      find.textContaining('Add your Nexus API key'),
      findsOneWidget,
      reason: 'no key, so no check',
    );
  });

  testWidgets('a pairing that cannot publish shows the command to run at '
      'home, and copies it', (tester) async {
    tester.view.physicalSize = const Size(1400, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    String? copied;
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async {
        if (call.method == 'Clipboard.setData') {
          copied = (call.arguments as Map)['text'] as String;
        }
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    final depot = home()..denied = {'has', 'put', 'publish', 'set_channel'};
    var picked = 0;
    final shelf = await _openTab(
      tester,
      depot,
      pick: () async {
        picked++;
        return null;
      },
    );
    expect(shelf.mayPublish, isFalse);

    await tester.tap(find.text('Camera').first);
    await tester.pumpAndSettle();
    expect(find.textContaining('up to 512 MiB'), findsNothing);
    await tester.tap(find.text('Publish another version from home…'));
    await tester.runAsync(() => pumpEventQueue());
    await tester.pumpAndSettle();

    expect(picked, 0, reason: 'no archive is asked for, to be refused');
    expect(depot.published, isEmpty);
    expect(find.textContaining('does not allow publishing'), findsOneWidget);
    expect(find.text('Camera.pak'), findsOneWidget);
    expect(
      find.textContaining(
        "kuri-pub-upload STATE 'mod.bg3' 'Camera' "
        "'VERSION' DIR",
      ),
      findsOneWidget,
    );
    await tester.ensureVisible(find.text('Copy the command'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Copy the command'));
    await tester.pumpAndSettle();
    expect(copied, startsWith("kuri-pub-upload STATE 'mod.bg3' 'Camera'"));
    expect(copied!.split('\n'), hasLength(3));
    expect(find.text('Copied'), findsOneWidget);
  });

  testWidgets('a search typed outlives the toolbar\'s change of shape at '
      '600 px', (tester) async {
    tester.view.physicalSize = const Size(1400, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await _openTab(tester, home());
    expect(find.text('Tooltips'), findsWidgets);

    await tester.enterText(find.byType(TextField), 'cam');
    await tester.pumpAndSettle();
    expect(find.text('Tooltips'), findsNothing);
    expect(find.text('Camera'), findsWidgets);

    for (final width in [500.0, 1400.0]) {
      tester.view.physicalSize = Size(width, 1000);
      await tester.pumpAndSettle();
      expect(
        tester.widget<TextField>(find.byType(TextField)).controller!.text,
        'cam',
        reason: 'at $width px',
      );
      expect(find.text('Tooltips'), findsNothing, reason: 'at $width px');
      expect(find.text('Camera'), findsWidgets, reason: 'at $width px');
    }
  });
}

/// The front on `depot`, at the patch tab, its shelf loaded.
Future<Shelf> _openTab(
  WidgetTester tester,
  MemoryDepot depot, {
  Future<PickedArchive?> Function()? pick,
}) async {
  SharedPreferences.setMockInitialValues({});
  final front = Front();
  await tester.runAsync(() => front.openOn(Depot(depot)));
  late Shelf shelf;
  await tester.pumpWidget(
    KuriPub(
      front: front,
      shelfFor: (d) =>
          shelf = Shelf(d, fetch: FakeNexus().call, openKeys: NexusKey.open),
      hooks: PatchHooks(
        openLink: (_) {},
        pickArchive: pick ?? () async => null,
      ),
    ),
  );
  await tester.tap(find.text('Patch'));
  await tester.pumpAndSettle();
  await tester.runAsync(() async {
    while (shelf.loading || shelf.items.isEmpty) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
  });
  await tester.pumpAndSettle();
  return shelf;
}

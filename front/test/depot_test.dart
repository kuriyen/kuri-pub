// The front end's second implementation of the contract (lib/depot.dart)
// against replies the Rust contract crate encoded: each reply decodes to what
// the depot meant, and each call asks with the arguments the contract names.

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/depot.dart';

import 'fake_client.dart';
import 'memory_depot.dart';

const camera10 = Digest(
  'sha256',
  '4ca7cc66054848429faff4dfb493f3c96ce4541eca60b81634676e401d4d3db4',
);
const camera11 = Digest(
  'sha256',
  '0c037ddb9eed4156594108300e73313b0357927dc9856d13aa5ffdb67ef836c0',
);

void main() {
  late FakeClient client;
  late Depot depot;

  test('a CBOR integer reads the same as an int or a BigInt', () {
    // The web's decoder may give a BigInt where the VM's gives an int.
    expect(cborInt(7), 7);
    expect(cborInt(BigInt.from(7)), 7);
    expect(cborIntOrNull(BigInt.from(7)), 7);
    expect(cborIntOrNull(null), isNull);
    expect(() => cborInt('7'), throwsA(isA<TypeError>()));
  });

  setUp(() {
    client = FakeClient({
      'kinds': golden('kinds'),
      'list': golden('list'),
      'versions': golden('versions'),
      'deliver': golden('deliver'),
    });
    depot = Depot(client);
  });

  test('kinds', () async {
    final kinds = await depot.kinds();
    expect(
      [for (final k in kinds) '${k.kind}:${k.names}'],
      ['app:1', 'mod.bg3:3'],
    );
    expect(client.asked.single.method, 'kinds');
    expect(client.asked.single.args, <Object?, Object?>{});
  });

  test('a page of names, with channels and the cursor', () async {
    final page = await depot.list('mod.bg3', after: 'Alpha');
    expect(page.items.map((i) => i.name), ['Camera', '筆記']);
    expect(page.items.first.versions, 2);
    expect(page.items.first.channels, {'stable': '1.1'});
    expect(page.items.last.channels, isEmpty);
    expect(page.next, '筆記');
    expect(client.asked.single.args, {'kind': 'mod.bg3', 'after': 'Alpha'});
  });

  test('no cursor is sent when none is given', () async {
    await depot.list('app');
    expect(client.asked.single.args, {'kind': 'app'});
  });

  test('a page of versions', () async {
    final page = await depot.versions('mod.bg3', 'Camera');
    expect(page.items.map((i) => i.version), ['1.0', '1.1']);
    expect(page.items.map((i) => i.manifest), [camera10, camera11]);
    expect(
      page.items.last.published,
      DateTime.fromMillisecondsSinceEpoch(1764633600123, isUtc: true),
    );
    expect(page.next, isNull);
    expect(client.asked.single.args, {'kind': 'mod.bg3', 'name': 'Camera'});
  });

  test('a version with files', () async {
    client.replies['manifest'] = golden('manifest_files');
    final m = await depot.manifest('mod.bg3', 'Camera', '1.1');
    expect([m.kind, m.name, m.version], ['mod.bg3', 'Camera', '1.1']);
    expect(m.digest.alg, 'sha256');
    expect(m.digest.hex, hasLength(64));
    expect(
      [for (final f in m.files) '${f.path}:${f.size}'],
      ['Camera.pak:10', 'info.json:2'],
    );
    expect(m.deps, isEmpty);
    expect(m.meta, {'game': 'bg3'});
    expect(m.isList, isFalse);
    expect(client.asked.single.args, {
      'kind': 'mod.bg3',
      'name': 'Camera',
      'version': '1.1',
    });
  });

  test('a list: no files, some deps', () async {
    client.replies['manifest'] = golden('manifest_list');
    final m = await depot.manifest('mod.bg3', 'Evening', '1');
    expect(m.files, isEmpty);
    expect(
      [for (final d in m.deps) '${d.kind} ${d.name} ${d.req}'],
      ['mod.bg3 Camera 1.1', 'mod.bg3 Tweaks 3'],
    );
    expect(m.isList, isTrue);
  });

  test(
    'deliver sends digests and layout, and reads sizes past 32 bits',
    () async {
      final items = await depot.deliver([camera11], Layout.flat);
      expect(client.asked.single.args, {
        'manifests': [
          {'alg': 'sha256', 'hex': camera11.hex},
        ],
        'layout': 'flat',
      });
      expect(items.map((i) => '${i.name} ${i.dir} ${i.copied}/${i.files}'), [
        'Camera mod.bg3 2/2',
        'Big Eight mod.skyrimse/Big Eight/1 0/1',
      ]);
      expect(items.last.bytes, 8589934592);
    },
  );

  test("the depot's fault is read as `<code>: <detail>`", () async {
    client.replies['versions'] = const LinkError(
      fault: FaultCode.app,
      message: 'not_found: no such name',
    );
    await expectLater(
      depot.versions('mod.bg3', 'Nothing'),
      throwsA(
        isA<DepotFault>()
            .having((f) => f.code, 'code', 'not_found')
            .having((f) => f.detail, 'detail', 'no such name'),
      ),
    );
  });

  test('a fault that is not the depot\'s is passed on as it is', () async {
    client.replies['kinds'] = const LinkError(
      fault: FaultCode.denied,
      message: 'not paired',
    );
    await expectLater(depot.kinds(), throwsA(isA<LinkError>()));
  });

  group('a put closes its stream however it ends', () {
    final blob = Uint8List.fromList(List.generate(300 << 10, (i) => i * 3));
    final digest = Digest('sha256', MemoryDepot.hexOf(blob));
    late MemoryDepot memory;

    setUp(() => memory = MemoryDepot());

    test('stored', () async {
      expect(await Depot(memory).put(digest, blob), isTrue);
      expect(memory.blobs[digest.hex], blob);
      expect(memory.openPuts, isEmpty);
    });

    test('refused by the depot', () async {
      final wrong = Digest('sha256', MemoryDepot.hexOf([1]));
      await expectLater(
        Depot(memory).put(wrong, blob),
        throwsA(
          isA<DepotFault>().having((f) => f.code, 'code', 'digest_mismatch'),
        ),
      );
      expect(memory.openPuts, isEmpty);
    });

    test('broken on the way', () async {
      memory.putBreaks = true;
      await expectLater(
        Depot(memory).put(digest, blob),
        throwsA(isA<LinkError>()),
      );
      expect(memory.blobs, isEmpty);
      expect(memory.openPuts, isEmpty);
    });

    test('refused before it opens: no stream', () async {
      memory.denied = {'put'};
      await expectLater(
        Depot(memory).put(digest, blob),
        throwsA(isA<LinkError>()),
      );
      expect(memory.asked, ['put']);
      expect(memory.openPuts, isEmpty);
    });
  });
}

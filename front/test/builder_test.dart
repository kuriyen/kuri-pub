// The front end's side of the builder's conversation (lib/builder.dart)
// against items the Rust crate encoded (test/golden/chat_*.cbor): what the
// person says is the item the builder reads, and the builder's events,
// however they are cut on the way, read as the events they are.

import 'dart:typed_data';

import 'package:cbor/cbor.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/builder.dart';
import 'package:kuri_pub_front/depot.dart';

import 'fake_client.dart';

const manifest = Digest(
  'sha256',
  '05b3abf2579a5eb66403cd78be557fd860633a1fe2103c7642030defe32c657f',
);
const patch = Digest(
  'sha256',
  'a4895eb44afc336fecbba6e520cd67e178dace0276655d102fceffa8e5f70570',
);

/// The events of `chat_events.cbor`, `null` for the item a newer builder
/// might send.
List<ChatEvent?> eventsIn(List<CborValue> items) => [
  for (final i in items) readEvent(i),
];

void checkGoldenEvents(List<ChatEvent?> got) {
  expect(got.length, 6);
  expect(got.sublist(0, 4), [
    const Step('writing'),
    const Said('I made it blue.'),
    const Step('building'),
    null,
  ]);
  final c = got[4] as Candidate;
  expect(
    [c.version, c.manifest, c.patch, c.channel],
    ['1.0+p1', manifest, patch, 'preview'],
  );
  expect((got[5] as Failed).why, 'the build or its test failed:\nerror');
}

void main() {
  test('what the person says is the item the builder reads', () {
    expect(encodeSay('make the button blue'), golden('chat_message'));
    expect(() => encodeSay('é' * (maxSay ~/ 2 + 1)), throwsArgumentError);
  });

  test('the builder\'s events, cut anywhere on the way', () {
    final bytes = golden('chat_events');
    for (final cut in [1, 2, 7, 64, bytes.length]) {
      final reader = ItemReader();
      final items = <CborValue>[];
      for (var at = 0; at < bytes.length; at += cut) {
        final end = at + cut < bytes.length ? at + cut : bytes.length;
        items.addAll(reader.add(bytes.sublist(at, end)));
      }
      checkGoldenEvents(eventsIn(items));
    }
  });

  test('what breaks the rules ends the conversation', () {
    final two = CborMap({
      CborString('say'): CborString('a'),
      CborString('step'): CborString('b'),
    });
    expect(() => readEvent(two), throwsFormatException);
    expect(() => readEvent(CborString('x')), throwsFormatException);
    // A header that announces a text over 64 KiB is refused before it
    // comes; so is an item that is whole only past 64 KiB.
    expect(
      () => ItemReader().add([0x7a, 0x00, 0x01, 0x00, 0x00]),
      throwsFormatException,
    );
    final fits = [0x7a, 0x00, 0x00, 0xff, 0xf0, ...Uint8List(0xfff0)];
    expect(ItemReader().add(fits).length, 1);
    final over = [
      0xa1, 0x61, 0x78, // {"x": the text below}
      0x7a, 0x00, 0x00, 0xff, 0xff, ...Uint8List(0xffff),
    ];
    expect(() => ItemReader().add(over), throwsFormatException);
    // An array whose header fits, of elements each small, that is not
    // whole by 64 KiB.
    final reader = ItemReader();
    expect(reader.add([0x99, 0x75, 0x30]), isEmpty); // 30000 elements
    expect(
      () => reader.add([
        for (var k = 0; k < 25000; k++) ...[0x19, 1, 2],
      ]),
      throwsFormatException,
    );
    // A map of 40000 entries takes 80000 bytes at the least.
    expect(() => ItemReader().add([0xb9, 0x9c, 0x40]), throwsFormatException);
    // Indefinite lengths are not the contract's.
    expect(() => ItemReader().add([0xbf, 0xff]), throwsFormatException);
  });

  test('a builder that stops mid-item has broken the rules', () async {
    final bytes = golden('chat_events');
    final stream = FakeStream(bytes.sublist(0, bytes.length - 3));
    final client = FakeClient({}, streams: {'chat': stream});
    final chat = await Chat.open(client, 'app', 'page', 'stable');
    await expectLater(chat.events.toList(), throwsFormatException);
    expect(stream.disposed, 1, reason: 'the stream is closed');
  });

  test('a conversation whose stream breaks is over, and closed', () async {
    final stream = FakeStream(golden('chat_events'), chunk: 5, breaksAfter: 10);
    final client = FakeClient({}, streams: {'chat': stream});
    final chat = await Chat.open(client, 'app', 'page', 'stable');
    await expectLater(chat.events.toList(), throwsA(isA<LinkError>()));
    expect(stream.disposed, 1);
    await expectLater(chat.say('more'), throwsStateError);
    await chat.finish();
    expect(stream.finished, 0, reason: 'nothing is left to finish');
  });

  test('a conversation, opened, said to, and read to its end', () async {
    final stream = FakeStream(golden('chat_events'), chunk: 5);
    final client = FakeClient({}, streams: {'chat': stream});
    final chat = await Chat.open(client, 'app', 'page', 'stable');
    expect(client.asked.single.method, 'chat');
    expect(client.asked.single.args, {
      'kind': 'app',
      'name': 'page',
      'channel': 'stable',
    });
    await chat.say('make the button blue');
    await chat.finish();
    await chat.finish();
    // The item no key of which this reader knows is not an event.
    final events = await chat.events.toList();
    checkGoldenEvents([...events.take(3), null, ...events.skip(3)]);
    expect(stream.written, [golden('chat_message')]);
    expect(stream.finished, 1);
    expect(stream.disposed, 1, reason: 'the stream is closed at its end');
  });

  test('the builder\'s refusal is its fault', () async {
    final client = FakeClient(
      {},
      streams: {
        'chat': const LinkError(
          fault: FaultCode.app,
          message: 'busy: the builder holds a conversation already',
        ),
      },
    );
    expect(
      () => Chat.open(client, 'app', 'page', '1.0'),
      throwsA(isA<DepotFault>().having((f) => f.code, 'code', 'busy')),
    );
  });

  test('a channel\'s position, and moving it only from there', () async {
    final client = FakeClient({
      'manifest': golden('manifest_list'),
      'set_channel': golden('set_channel'),
    });
    final depot = Depot(client);
    final at = await depot.onChannel('mod.bg3', 'Evening', 'stable');
    expect(at, (version: '1', seq: 2));
    expect(client.asked.last.args, {
      'kind': 'mod.bg3',
      'name': 'Evening',
      'channel': 'stable',
    });
    final moved = await depot.setChannel(
      'app',
      'page',
      'stable',
      '1.0+p1',
      expect: 2,
    );
    expect(moved, (previous: '1.0', seq: 3));
    expect(client.asked.last.args, {
      'kind': 'app',
      'name': 'page',
      'channel': 'stable',
      'version': '1.0+p1',
      'expect': 2,
    });
  });

  test('a channel that does not exist yet is at nothing', () async {
    final client = FakeClient({
      'manifest': const LinkError(
        fault: FaultCode.app,
        message: 'not_found: no channel stable',
      ),
    });
    expect(await Depot(client).onChannel('app', 'page', 'stable'), isNull);
  });
}

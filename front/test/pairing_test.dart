// Opening the page with a ticket: one that is spent, out of date or never
// answered ends in words the person can act on, not in a wait without end.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/widgets.dart' show Size;
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart' show FaultCode, LinkError, PeerAddr;
import 'package:shared_preferences/shared_preferences.dart';

import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/home.dart';
import 'package:kuri_pub_front/main.dart';

final _key = Uint8List.fromList(List.filled(32, 7));
const _kept = PeerAddr(id: 'kept', addrs: [], relays: ['https://relay.test']);
const _new = PeerAddr(id: 'new', addrs: [], relays: ['https://relay.test']);

/// A key kept from before, and a home too if `paired`.
void keep({bool paired = false}) => SharedPreferences.setMockInitialValues({
  'kuri-pub.key': base64.encode(_key),
  if (paired)
    'kuri-pub.home': jsonEncode({
      'id': _kept.id,
      'addrs': _kept.addrs,
      'relays': _kept.relays,
    }),
});

/// What `connectWith` throws, so a test sees the page went on to connect.
class Connected implements Exception {
  Connected(this.key, this.home);
  final Uint8List key;
  final PeerAddr home;
}

Front front(Future<PeerAddr> Function() pairs) => Front()
  ..pairingSlow = const Duration(milliseconds: 20)
  ..pairingPatience = const Duration(milliseconds: 80)
  ..pairWith = ((key, ticket) => pairs())
  ..connectWith = ((key, home) => throw Connected(key, home));

void main() {
  test('a ticket never answered says so, then gives up on it', () async {
    keep();
    final f = front(() => Completer<PeerAddr>().future);
    final said = <(Phase, String?)>[];
    f.addListener(() => said.add((f.phase, f.notice)));
    await f.open('KURI-LINK:ANY');
    // While it still waits: the note, before giving up.
    expect([
      for (final (phase, notice) in said)
        if (phase == Phase.pairing) notice,
    ], contains(allOf(startsWith('No answer'), endsWith('…'))));
    expect(f.phase, Phase.staleTicket);
    expect(f.statusIsError, isTrue);
    expect(f.notice, contains('10 minutes'));
    expect(f.notice, contains('may be off'));
    expect(f.notice, isNot(contains('yet')), reason: 'it gave up');
  });

  test('a ticket the home refused is named as spent or out of date', () async {
    keep();
    final f = front(
      () => throw const LinkError(fault: FaultCode.denied, message: 'no'),
    );
    await f.open('KURI-LINK:ANY');
    expect(f.phase, Phase.staleTicket);
    expect(f.notice, startsWith('The home refused this link'));
  });

  test('no way through to the home is the same as no answer', () async {
    keep();
    final f = front(() => throw const LinkError(message: 'timed out'));
    await f.open('KURI-LINK:ANY');
    expect(f.phase, Phase.staleTicket);
    expect(f.notice, contains('may be off'));
  });

  test('text that is not a ticket is a damaged ticket', () async {
    keep();
    final f = front(() => throw const DamagedTicket('not a pairing ticket'));
    await f.open('KURI-LINK:ANY');
    expect(f.phase, Phase.damagedTicket);
  });

  test('a page paired already goes on with its pairing', () async {
    keep(paired: true);
    final f = front(
      () => throw const LinkError(fault: FaultCode.denied, message: 'no'),
    );
    final opening = f.open('KURI-LINK:ANY');
    await expectLater(
      opening,
      throwsA(
        isA<Connected>()
            .having((c) => c.home.id, 'home', _kept.id)
            .having((c) => c.key, 'key', _key),
      ),
    );
  });

  test('a ticket redeemed is kept, and the page connects with it', () async {
    keep(paired: true);
    final f = front(() async => _new);
    await expectLater(
      f.open('KURI-LINK:ANY'),
      throwsA(isA<Connected>().having((c) => c.home.id, 'home', _new.id)),
    );
    final kept = await Keep.open();
    expect(kept.home?.id, _new.id);
    expect(kept.key, _key);
  });

  test('another failure is shown as it is', () async {
    keep();
    final f = front(
      () => throw const LinkError(fault: FaultCode.app, message: 'broke'),
    );
    await expectLater(f.open('KURI-LINK:ANY'), throwsA(isA<LinkError>()));
    expect(f.phase, Phase.failed);
    expect(f.status, contains('broke'));
  });

  testWidgets('the page shows why a link did not pair, whole', (tester) async {
    await tester.binding.setSurfaceSize(const Size(1280, 800));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    keep();
    final f = front(
      () => throw const LinkError(fault: FaultCode.denied, message: 'no'),
    );
    await tester.pumpWidget(KuriPub(front: f));
    await tester.runAsync(() => f.open('KURI-LINK:ANY'));
    await tester.pump();
    expect(find.text(f.notice!), findsOneWidget);
    expect(find.text('Pair this browser'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}

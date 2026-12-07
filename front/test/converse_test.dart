// The conversation on screen, driven as a person drives it: open a version,
// say what should change, see the agent's words and the candidate, and keep
// it, which moves `stable` from where it was just seen.

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_front/builder.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/main.dart';

import 'fake_client.dart';

void main() {
  late FakeClient depot;
  late Front front;

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 5; i++) {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }
  }

  Future<void> start(WidgetTester tester, FakeClient builder) async {
    // Tall enough that the version's panel is built: a list builds only
    // what is on screen.
    tester.view.physicalSize = const Size(1600, 3200);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    depot = FakeClient({
      'kinds': golden('kinds'),
      'list': golden('list'),
      'versions': golden('versions'),
      'manifest': golden('manifest_files'),
      'set_channel': golden('set_channel'),
    });
    front = Front();
    await tester.runAsync(() => front.openOn(Depot(depot), builder: builder));
    await tester.pumpWidget(KuriPub(front: front));
    for (final f in [
      find.text('mod.bg3  3'),
      find.text('Camera'),
      find.text('1.1'),
    ]) {
      await tester.tap(f.first);
      await settle(tester);
    }
    expect(find.text('Ask for a change'), findsOneWidget);
  }

  Future<void> say(WidgetTester tester, String words) async {
    await tester.enterText(find.byType(TextField), words);
    await tester.tap(find.widgetWithText(FilledButton, 'Send'));
    await settle(tester);
  }

  testWidgets('a change asked for, its candidate seen and kept', (
    tester,
  ) async {
    final stream = FakeStream(golden('chat_events'), chunk: 9);
    final builder = FakeClient({}, streams: {'chat': stream});
    await start(tester, builder);
    await say(tester, 'make the button blue');

    expect(builder.asked.single.args, {
      'kind': 'mod.bg3',
      'name': 'Camera',
      'version': '1.1',
    });
    expect(stream.written, [golden('chat_message')]);
    for (final shown in [
      'make the button blue',
      'writing',
      'I made it blue.',
      'building',
      'the build or its test failed:\nerror',
    ]) {
      expect(find.text(shown), findsOneWidget, reason: shown);
    }
    expect(find.text('1.0+p1 at preview'), findsOneWidget);

    // Keeping it reads where stable is, and moves it only from there.
    depot.replies['manifest'] = golden('manifest_list');
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await settle(tester);
    expect(depot.asked.last.method, 'set_channel');
    expect(depot.asked.last.args, {
      'kind': 'mod.bg3',
      'name': 'Camera',
      'channel': 'stable',
      'version': '1.0+p1',
      'expect': 2,
    });
    expect(find.text('stable: 1.0 → 1.0+p1'), findsOneWidget);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Kept'))
          .onPressed,
      isNull,
    );
  });

  testWidgets('a word that goes out after the panel is gone', (tester) async {
    final opened = Completer<void>();
    final builder = FakeClient(
      {},
      streams: {'chat': FakeStream(golden('chat_events'))},
    )..gate = opened.future;
    await start(tester, builder);
    await tester.enterText(find.byType(TextField), 'make the button blue');
    await tester.tap(find.widgetWithText(FilledButton, 'Send'));
    await settle(tester);
    // Another kind picked while the builder opens the conversation.
    await tester.runAsync(() => front.showNames('mod.bg3'));
    await settle(tester);
    expect(find.text('Ask for a change'), findsNothing);
    opened.complete();
    await settle(tester);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a builder that refuses says why on the page', (tester) async {
    final builder = FakeClient(
      {},
      streams: {
        'chat': const LinkError(
          fault: FaultCode.app,
          message: 'not_patchable: Camera 1.1 has no source to change',
        ),
      },
    );
    await start(tester, builder);
    await say(tester, 'make the button blue');
    expect(
      find.text('not_patchable: Camera 1.1 has no source to change'),
      findsOneWidget,
    );
    expect(find.widgetWithText(FilledButton, 'Keep'), findsNothing);
  });

  testWidgets('stable moved meanwhile is not moved back', (tester) async {
    final builder = FakeClient(
      {},
      streams: {'chat': FakeStream(golden('chat_events'))},
    );
    await start(tester, builder);
    await say(tester, 'make the button blue');
    depot.replies['manifest'] = golden('manifest_list');
    depot.replies['set_channel'] = const LinkError(
      fault: FaultCode.app,
      message: 'channel_moved: stable is at 4',
    );
    await tester.tap(find.widgetWithText(FilledButton, 'Keep'));
    await settle(tester);
    expect(
      find.text('stable moved meanwhile; look at it again before keeping'),
      findsOneWidget,
    );
    expect(find.widgetWithText(FilledButton, 'Keep'), findsOneWidget);
  });

  Future<Front> frontOn(FakeClient builder, [FakeClient? depot]) async {
    final front = Front();
    await front.openOn(
      Depot(depot ?? FakeClient({'kinds': golden('kinds')})),
      builder: builder,
    );
    return front;
  }

  Manifest version(String v) => Manifest(
    kind: 'app',
    name: 'page',
    version: v,
    digest: const Digest('sha256', 'x'),
    files: const [FileEntry('index.html', 1)],
    deps: const [],
    meta: const {},
  );

  test('a second word waits for the conversation the first opens', () async {
    final stream = FakeStream(golden('chat_events'), holds: true);
    final builder = FakeClient({}, streams: {'chat': stream});
    final front = await frontOn(builder);
    front.detail = version('1.0');
    final sent = await Future.wait([front.converse('a'), front.converse('b')]);
    expect(sent, [true, true]);
    expect(builder.asked.length, 1);
    expect(stream.written, [encodeSay('a'), encodeSay('b')]);
  });

  test('words not sent are not shown as said, and say why', () async {
    final stream = FakeStream(golden('chat_events'), holds: true);
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    front.detail = version('1.0');
    expect(await front.converse('é' * maxSay), isFalse);
    final lines = front.conversation!.lines;
    expect(lines.where((l) => l.who == 'you'), isEmpty);
    expect(lines.last.who, 'error');
    expect(stream.written, isEmpty);
  });

  test('after Done, nothing more is said until the builder ends', () async {
    final stream = FakeStream(golden('chat_events'), holds: true);
    final builder = FakeClient({}, streams: {'chat': stream});
    final front = await frontOn(builder);
    front.detail = version('1.0');
    await front.converse('a');
    final c = front.conversation!;
    // The builder keeps its side open until it has read the end of ours.
    final reading = c.done;
    await front.endConversation();
    expect(c.finished, isTrue);
    await reading;
    expect(stream.finished, 1);
    // Ended on both sides now: the next word opens a new conversation.
    builder.streams['chat'] = FakeStream(golden('chat_events'), holds: true);
    expect(await front.converse('b'), isTrue);
    expect(builder.asked.length, 2);
    expect(stream.written, [encodeSay('a')]);
  });

  test('a word while the builder finishes is refused, not lost', () async {
    final stream = FakeStream(Uint8List(0), holds: true);
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    front.detail = version('1.0');
    await front.converse('a');
    final c = front.conversation!;
    c.finished = true; // Done pressed; the builder is still at work.
    expect(await front.converse('b'), isFalse);
    expect(stream.written, [encodeSay('a')]);
    expect(c.lines.last.who, 'error');
  });

  test('a refusal that is not the depot\'s is shown on Keep', () async {
    final depot = FakeClient({
      'kinds': golden('kinds'),
      'manifest': golden('manifest_list'),
      'set_channel': const LinkError(
        fault: FaultCode.denied,
        message: 'not granted: pub/set_channel',
      ),
    });
    final stream = FakeStream(golden('chat_events'));
    final front = await frontOn(
      FakeClient({}, streams: {'chat': stream}),
      depot,
    );
    front.detail = version('1.0');
    await front.converse('a');
    await front.conversation!.done;
    await front.keep(front.conversation!.candidates.single);
    expect(front.conversation!.lines.last.text, contains('not granted'));
    expect(front.conversation!.kept, isNull);
  });

  test('a stream that breaks as it is ended ends the conversation', () async {
    final stream = FakeStream(Uint8List(0), holds: true, breaksOnFinish: true);
    final builder = FakeClient({}, streams: {'chat': stream});
    final front = await frontOn(builder);
    front.detail = version('1.0');
    await front.converse('a');
    final c = front.conversation!;
    await front.endConversation();
    expect(c.open, isFalse);
    expect(c.lines.last.text, contains('reset'));
    // And the next word opens another.
    builder.streams['chat'] = FakeStream(golden('chat_events'), holds: true);
    expect(await front.converse('b'), isTrue);
    expect(builder.asked.length, 2);
  });

  test('switching versions over a broken stream opens the next', () async {
    final builder = FakeClient(
      {},
      streams: {
        'chat': FakeStream(Uint8List(0), holds: true, breaksOnFinish: true),
      },
    );
    final front = await frontOn(builder);
    front.detail = version('1.0');
    await front.converse('a');
    builder.streams['chat'] = FakeStream(golden('chat_events'), holds: true);
    front.detail = version('1.1');
    expect(await front.converse('b'), isTrue);
    expect(front.conversation!.version, '1.1');
  });

  test('another version ends the conversation on the one before', () async {
    final first = FakeStream(golden('chat_events'), holds: true);
    final builder = FakeClient({}, streams: {'chat': first});
    final front = await frontOn(builder);
    front.detail = version('1.0');
    await front.converse('a');
    await front.converse('b');
    expect(builder.asked.length, 1, reason: 'one conversation for one version');
    expect(first.finished, 0);
    // The builder ends the first only once it is told to: the second
    // opens after that.
    builder.streams['chat'] = FakeStream(golden('chat_events'), holds: true);
    front.detail = version('1.1');
    await front.converse('c');
    expect(first.finished, 1, reason: 'the builder is let go of the first');
    expect(builder.asked.length, 2);
    expect(front.conversation!.version, '1.1');
  });
}

// Asking for a change to this app from its settings, driven as a person
// drives it: open Settings, say what should change, see the agent's words,
// and once the change is live the page reloads into it. Undo takes it back,
// but only from where the change put it.

import 'dart:typed_data';

import 'dart:async';

import 'package:cbor/cbor.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
import 'package:kuri_pub_app/builder.dart';
import 'package:kuri_pub_app/depot.dart';
import 'package:kuri_pub_app/front.dart';
import 'package:kuri_pub_app/home.dart';
import 'package:kuri_pub_app/main.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'fake_client.dart';

const page = ThisApp('app', 'page', 'stable');

/// Storage that refuses to keep a change, as a full or locked one does.
class RefusingKeep extends Keep {
  RefusingKeep(super.prefs);

  @override
  Future<void> setLastChange(Change? change) =>
      Future.error(StateError('storage refused'));
}

void main() {
  late FakeClient depot;
  late Front front;
  late int reloads;
  // This tab's mark to open Settings after a reload.
  var marked = false;

  setUp(() {
    SharedPreferences.setMockInitialValues({});
    reloads = 0;
    marked = false;
  });

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 5; i++) {
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pump();
    }
  }

  Future<Keep> keep() async => Keep(await SharedPreferences.getInstance());

  Future<Front> frontOn(
    FakeClient builder, {
    // Reaches the builder only when asked, saying for which app, instead of
    // starting with it.
    List<String>? reached,
    FakeClient? on,
    ThisApp? app = page,
    Keep? kept,
  }) async {
    depot =
        on ??
        FakeClient({
          'kinds': golden('kinds'),
          'manifest': golden('manifest_list'),
          'set_channel': golden('set_channel'),
        });
    final front = Front()
      ..reload = (() => reloads++)
      ..reloadAfter = Duration.zero
      ..markReopen = (() => marked = true)
      ..takeReopen = () {
        final was = marked;
        marked = false;
        return was;
      };
    await front.openOn(
      Depot(depot),
      builder: reached == null ? builder : null,
      reachBuilder: reached == null
          ? null
          : (kind, name) async {
              reached.add(builderFor(kind, name));
              return builder;
            },
      app: app,
      keep: kept ?? await keep(),
    );
    return front;
  }

  Future<void> start(WidgetTester tester, FakeClient builder) async {
    await tester.runAsync(() async => front = await frontOn(builder));
    await tester.pumpWidget(KuriPub(front: front));
    await tester.tap(find.byTooltip('Settings'));
    await settle(tester);
    await tester.pumpAndSettle();
    expect(find.text('Ask for a change'), findsOneWidget);
  }

  Future<void> say(WidgetTester tester, String words) async {
    await tester.enterText(find.byType(TextField), words);
    await tester.tap(find.widgetWithText(FilledButton, 'Send'));
    await settle(tester);
  }

  testWidgets('a change asked for in Settings goes live and reloads', (
    tester,
  ) async {
    final stream = FakeStream(golden('chat_live'), chunk: 9);
    final builder = FakeClient({}, streams: {'chat': stream});
    await start(tester, builder);
    await say(tester, 'make the button blue');

    expect(builder.asked.single.args, {
      'kind': 'app',
      'name': 'page',
      'channel': 'stable',
    });
    expect(stream.written, [golden('chat_message')]);
    for (final shown in [
      'make the button blue',
      'writing',
      'I made it blue.',
      'building',
      'done; the server is switching to it',
    ]) {
      expect(find.text(shown), findsOneWidget, reason: shown);
    }
    // No version for the person to keep: the page loads the new one.
    expect(find.widgetWithText(FilledButton, 'Keep'), findsNothing);
    // The reload waits for the last change to be kept, then for "Done" to
    // be read.
    await tester.runAsync(() => Future<void>.delayed(Durations.short1));
    await tester.pump(const Duration(seconds: 2));
    await settle(tester);
    expect(find.text('Done. Loading the new version…'), findsOneWidget);
    expect(reloads, 1);
    // Undo is what the builder said it moved, not what the page read.
    expect(
      front.lastChange,
      const Change('app', 'page', 'stable', '1.0', '1.0+p1', 3),
    );
  });

  testWidgets('no Settings when the server does not say what app this is', (
    tester,
  ) async {
    await tester.runAsync(
      () async => front = await frontOn(FakeClient({}), app: null),
    );
    await tester.pumpWidget(KuriPub(front: front));
    expect(find.byTooltip('Settings'), findsNothing);
    expect(await tester.runAsync(() => front.converse('a')), isFalse);
  });

  testWidgets('a version page has no conversation any more', (tester) async {
    await tester.runAsync(
      () async => front = await frontOn(
        FakeClient({}),
        on: FakeClient({
          'kinds': golden('kinds'),
          'list': golden('list'),
          'versions': golden('versions'),
          'manifest': golden('manifest_files'),
        }),
      ),
    );
    tester.view.physicalSize = const Size(1600, 3200);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(KuriPub(front: front));
    for (final f in [
      find.text('mod.bg3  3'),
      find.text('Camera'),
      find.text('1.1'),
    ]) {
      await tester.tap(f.first);
      await settle(tester);
    }
    expect(find.text('2 files'), findsOneWidget);
    expect(find.text('Ask for a change'), findsNothing);
  });

  testWidgets('a builder that refuses says why in Settings', (tester) async {
    final builder = FakeClient(
      {},
      streams: {
        'chat': const LinkError(
          fault: FaultCode.app,
          message: 'not_patchable: page 1 has no source to change',
        ),
      },
    );
    await start(tester, builder);
    await say(tester, 'make the button blue');
    expect(
      find.text('not_patchable: page 1 has no source to change'),
      findsOneWidget,
    );
    expect(reloads, 0);
  });

  const change = Change('app', 'page', 'stable', '1.0', '1.0+p1', 3);

  /// A builder that answers `undo` with `reply`.
  FakeClient answeringUndo(
    Object reply, {
    Map<String, Object> streams = const {},
  }) => FakeClient({'undo': reply}, streams: streams);

  test(
    'a page not paired for its builder is told so, not a wire code',
    () async {
      final front = await frontOn(
        FakeClient(
          {},
          streams: {
            'chat': const LinkError(
              fault: FaultCode.denied,
              message: 'refused',
            ),
          },
        ),
      );
      await front.converse('make it blue');
      final said = front.conversation!.lines.last;
      expect(said.who, 'error');
      expect(said.text, contains('may not ask for changes to page'));
      expect(said.text, isNot(contains('refused')));
      // Undo, refused the same way.
      final undoing = await frontOn(
        FakeClient({
          'undo': const LinkError(fault: FaultCode.denied, message: 'refused'),
        }),
      );
      await (await keep()).setLastChange(change);
      expect(await undoing.undo(), isFalse);
      expect(undoing.undoError, contains('may not ask for changes to page'));
      // Kept, to be tried again once the page is paired for it.
      expect(undoing.lastChange, change);
      // Anything else is said as it is: no way through, and bad arguments,
      // which are no matter of pairing.
      for (final e in const [
        LinkError(message: 'no route'),
        LinkError(fault: FaultCode.badRequest, message: 'bad_args'),
      ]) {
        expect(Front.notPairedFor(e, 'page'), isNull);
      }
    },
  );

  test('each app has its own builder name, as the builder writes it', () {
    // The same string as kuri_pub::chat::app_for's test.
    expect(builderFor('app', 'kuri-pub'), 'pub-build:app:kuri-pub');
    expect(builderFor('mod.bg3', 'a.b'), 'pub-build:mod.bg3:a.b');
  });

  test('a conversation reaches the builder under this app\'s name', () async {
    final reached = <String>[];
    final front = await frontOn(
      FakeClient({}, streams: {'chat': FakeStream(Uint8List(0))}),
      reached: reached,
      app: const ThisApp('app', 'page', 'stable'),
    );
    await front.converse('make it blue');
    expect(reached, ['pub-build:app:page']);
  });

  test('Undo reaches the builder under its change\'s app name', () async {
    final reached = <String>[];
    final front = await frontOn(
      answeringUndo(golden('set_channel')),
      reached: reached,
    );
    await (await keep()).setLastChange(change);
    expect(await front.undo(), isTrue);
    expect(reached, ['pub-build:app:page']);
  });

  test('Undo asks the builder to take back its move', () async {
    final builder = answeringUndo(golden('set_channel'));
    final front = await frontOn(builder);
    await (await keep()).setLastChange(change);
    expect(await front.undo(), isTrue);
    expect(builder.asked.last.method, 'undo');
    // As the builder reads `undo` (kuri_pub::chat::UndoArgs).
    expect(
      builder.asked.last.args,
      cbor.decode(golden('undo_args')).toObject(),
    );
    expect(builder.asked.last.args, containsPair('from', '1.0+p1'));
    expect(builder.asked.last.args, containsPair('to', '1.0'));
    // The page moves no channel itself: its pairing may not.
    expect(depot.asked.where((a) => a.method == 'set_channel'), isEmpty);
    expect(reloads, 1);
    expect(front.lastChange, isNull);
  });

  test('Undo of a move that is not the builder\'s last is let go', () async {
    final front = await frontOn(
      answeringUndo(
        const LinkError(
          fault: FaultCode.app,
          message: 'not_found: the builder\'s last move of stable was not it',
        ),
      ),
    );
    await (await keep()).setLastChange(change);
    expect(await front.undo(), isFalse);
    expect(
      front.undoError,
      'This change is not the last one made: nothing undone',
    );
    expect(reloads, 0);
    expect(front.lastChange, isNull, reason: 'it would only be refused again');
  });

  test('Undo leaves alone a channel that moved since the change', () async {
    final front = await frontOn(
      answeringUndo(
        const LinkError(
          fault: FaultCode.app,
          message: 'channel_moved: stable is at 4',
        ),
      ),
    );
    await (await keep()).setLastChange(change);
    expect(await front.undo(), isFalse);
    expect(front.undoError, 'The app changed since: nothing undone');
    expect(reloads, 0);
    expect(front.lastChange, isNull, reason: 'it would only be refused again');
  });

  test('Undo that fails otherwise says why, and can be tried again', () async {
    final front = await frontOn(
      answeringUndo(const LinkError(message: 'no route to the home')),
    );
    await (await keep()).setLastChange(change);
    expect(await front.undo(), isFalse);
    expect(front.undoError, contains('no route to the home'));
    expect(front.lastChange, change);
  });

  test('the reload waits until the server serves the change', () async {
    final stream = FakeStream(golden('chat_live'));
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    final served = ['0.2.0', '0.2.0', '1.0+p1'];
    var asked = 0;
    front
      ..servingEvery = Duration.zero
      ..serving = () async => served[asked++ < 2 ? asked - 1 : 2];
    await front.converse('a');
    await front.conversation!.done;
    for (var i = 0; i < 20 && reloads == 0; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(reloads, 1);
    expect(asked, 3, reason: 'asked until it served the change');
    expect(
      front.conversation!.lines.last.text,
      'Done. Loading the new version…',
    );
  });

  test('a server that never follows is reloaded after a while', () async {
    final stream = FakeStream(golden('chat_live'));
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    front
      ..servingEvery = Duration.zero
      ..servingPatience = Duration.zero
      ..serving = () async => '0.2.0';
    await front.converse('a');
    await front.conversation!.done;
    for (var i = 0; i < 20 && reloads == 0; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(reloads, 1);
  });

  test('after the reload the conversation is there, in Settings', () async {
    final stream = FakeStream(golden('chat_live'));
    final kept = await keep();
    final before = await frontOn(
      FakeClient({}, streams: {'chat': stream}),
      kept: kept,
    );
    await before.converse('make the button blue');
    await before.conversation!.done;
    for (var i = 0; i < 20 && reloads == 0; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(reloads, 1);

    // The page loads again.
    final after = await frontOn(FakeClient({}), kept: kept);
    expect(after.reopenSettings, isTrue);
    final lines = after.conversation!.lines.map((l) => l.text).toList();
    expect(lines.first, 'make the button blue');
    expect(lines, contains('I made it blue.'));
    expect(lines.last, 'Done. Loading the new version…');
    expect(after.conversation!.open, isFalse);
    // Once only.
    expect((await frontOn(FakeClient({}), kept: kept)).reopenSettings, isFalse);
    // Kept for this app and channel only.
    final other = await frontOn(
      FakeClient({}),
      kept: kept,
      app: const ThisApp('app', 'page', 'beta'),
    );
    expect(other.conversation, isNull);
  });

  testWidgets('Settings opens by itself after a reload into a change', (
    tester,
  ) async {
    marked = true;
    await tester.runAsync(() async => front = await frontOn(FakeClient({})));
    await tester.pumpWidget(KuriPub(front: front));
    await tester.pumpAndSettle();
    expect(find.text('Ask for a change'), findsOneWidget);
  });

  test('a server that stalls answering is not waited for forever', () async {
    final stream = FakeStream(golden('chat_live'));
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    front
      ..servingPatience = const Duration(milliseconds: 20)
      ..serving = () => Completer<String?>().future;
    await front.converse('a');
    await front.conversation!.done;
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(reloads, 1);
  });

  test('Undo while a change waits for the server wins', () async {
    final stream = FakeStream(golden('chat_live'));
    final front = await frontOn(
      answeringUndo(golden('set_channel'), streams: {'chat': stream}),
    );
    // The server stays at what the change replaced: the change's wait goes
    // on, until Undo, which asks for exactly that.
    front
      ..servingEvery = const Duration(milliseconds: 1)
      // Long enough that a slow machine reaches Undo well within it.
      ..servingPatience = const Duration(milliseconds: 400)
      ..serving = () async => '1.0';
    await front.converse('a');
    await front.conversation!.done;
    for (var i = 0; i < 20 && front.lastChange == null; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(await front.undo(), isTrue);
    // Past the change's patience: had it not given up, it would reload too.
    await Future<void>.delayed(const Duration(milliseconds: 600));
    expect(reloads, 1, reason: 'Undo\'s reload only');
  });

  test('each app and channel keeps its own conversation', () async {
    final kept = await keep();
    await kept.setHistory('app', 'page', 'stable', [('you', 'on stable')]);
    await kept.setHistory('app', 'page', 'beta', [('you', 'on beta')]);
    expect(kept.history('app', 'page', 'stable'), [('you', 'on stable')]);
    expect(kept.history('app', 'page', 'beta'), [('you', 'on beta')]);
  });

  test('a change the page cannot remember still reloads', () async {
    final stream = FakeStream(golden('chat_live'));
    final front = await frontOn(
      FakeClient({}, streams: {'chat': stream}),
      kept: RefusingKeep(await SharedPreferences.getInstance()),
    );
    await front.converse('a');
    await front.conversation!.done;
    await Future<void>.delayed(Duration.zero);
    expect(front.conversation!.live, '1.0+p1');
    expect(reloads, 1);
    expect(front.lastChange, isNull);
  });

  test('Undo does not forget a newer change another tab kept', () async {
    final front = await frontOn(
      answeringUndo(
        const LinkError(
          fault: FaultCode.app,
          message: 'channel_moved: stable is at 4',
        ),
      ),
    );
    final kept = await keep();
    await kept.setLastChange(change);
    // Another tab's change lands while this Undo is on its way.
    const newer = Change('app', 'page', 'stable', '1.0+p1', '1.0+p2', 4);
    final undoing = front.undo();
    await kept.setLastChange(newer);
    expect(await undoing, isFalse);
    expect(front.lastChange, newer);
  });

  test('a change to another app or channel is not offered', () async {
    for (final other in [
      const Change('app', 'page', 'beta', '1.0', '1.0+p1', 3),
      const Change('app', 'other', 'stable', '1.0', '1.0+p1', 3),
    ]) {
      final builder = answeringUndo(golden('set_channel'));
      final front = await frontOn(builder);
      await (await keep()).setLastChange(other);
      expect(front.lastChange, isNull, reason: '$other');
      expect(await front.undo(), isFalse);
      expect(builder.asked, isEmpty);
    }
    expect(depot.asked.where((a) => a.method == 'set_channel'), isEmpty);
  });

  test('a second word waits for the conversation the first opens', () async {
    final stream = FakeStream(golden('chat_events'), holds: true);
    final builder = FakeClient({}, streams: {'chat': stream});
    final front = await frontOn(builder);
    final sent = await Future.wait([front.converse('a'), front.converse('b')]);
    expect(sent, [true, true]);
    expect(builder.asked.length, 1);
    expect(stream.written, [encodeSay('a'), encodeSay('b')]);
  });

  test('words not sent are not shown as said, and say why', () async {
    final stream = FakeStream(golden('chat_events'), holds: true);
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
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
    await front.converse('a');
    final c = front.conversation!;
    // The builder keeps its side open until it has read the end of ours.
    final reading = c.done;
    await front.endConversation();
    expect(c.finished, isTrue);
    await reading;
    expect(stream.finished, 1);
    // Ended on both sides now: the next word opens a new conversation,
    // and what was said before stays on screen.
    builder.streams['chat'] = FakeStream(golden('chat_events'), holds: true);
    expect(await front.converse('b'), isTrue);
    expect(builder.asked.length, 2);
    expect(stream.written, [encodeSay('a')]);
    expect(front.conversation!.lines.first.text, 'a');
  });

  test('a word while the builder finishes is refused, not lost', () async {
    final stream = FakeStream(Uint8List(0), holds: true);
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    await front.converse('a');
    final c = front.conversation!;
    c.finished = true; // Done pressed; the builder is still at work.
    expect(await front.converse('b'), isFalse);
    expect(stream.written, [encodeSay('a')]);
    expect(c.lines.last.who, 'error');
  });

  test('a stream that breaks as it is ended ends the conversation', () async {
    final stream = FakeStream(Uint8List(0), holds: true, breaksOnFinish: true);
    final builder = FakeClient({}, streams: {'chat': stream});
    final front = await frontOn(builder);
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

  test('a candidate on another channel is shown, not loaded', () async {
    final stream = FakeStream(golden('chat_events'));
    final front = await frontOn(FakeClient({}, streams: {'chat': stream}));
    await front.converse('a');
    await front.conversation!.done;
    expect(
      front.conversation!.lines.map((l) => l.text),
      contains('1.0+p1, at preview'),
    );
    expect(front.conversation!.live, isNull);
    expect(reloads, 0);
  });
}

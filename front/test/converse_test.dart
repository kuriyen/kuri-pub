// The conversation on screen, driven as a person drives it: open a version,
// say what should change, see the agent's words and the candidate, and keep
// it, which moves `stable` from where it was just seen.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_link/kuri_link.dart';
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

  test('another version ends the conversation on the one before', () async {
    final first = FakeStream(golden('chat_events'), holds: true);
    final builder = FakeClient({}, streams: {'chat': first});
    final front = Front();
    await front.openOn(
      Depot(FakeClient({'kinds': golden('kinds')})),
      builder: builder,
    );
    Manifest version(String v) => Manifest(
      kind: 'app',
      name: 'page',
      version: v,
      digest: const Digest('sha256', 'x'),
      files: const [FileEntry('index.html', 1)],
      deps: const [],
      meta: const {},
    );
    front.detail = version('1.0');
    await front.converse('a');
    await front.converse('b');
    expect(builder.asked.length, 1, reason: 'one conversation for one version');
    expect(first.finished, 0);
    front.detail = version('1.1');
    await front.converse('c');
    expect(first.finished, 1, reason: 'the builder is let go of the first');
    expect(builder.asked.length, 2);
    expect(front.conversation!.version, '1.1');
  });
}

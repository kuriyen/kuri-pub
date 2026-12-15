// The screen, driven as a person drives it: pick a kind, a name and a
// version's box, press "Deliver to the share", and the depot is asked to
// deliver exactly that version. The harness reaches the same steps through
// window.kuriPub and so never touches these controls.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:kuri_pub_front/depot.dart';
import 'package:kuri_pub_front/front.dart';
import 'package:kuri_pub_front/main.dart';

import 'depot_test.dart' show camera10;
import 'fake_client.dart';

void main() {
  testWidgets('a version picked on screen is the one delivered', (
    tester,
  ) async {
    final client = FakeClient({
      'kinds': golden('kinds'),
      'list': golden('list'),
      'versions': golden('versions'),
      'deliver': golden('deliver'),
    });
    final front = Front();
    await tester.runAsync(() => front.openOn(Depot(client)));
    await tester.pumpWidget(KuriPub(front: front));

    Future<void> tap(Finder f) async {
      await tester.tap(f);
      await tester.runAsync(() => Future<void>.delayed(Duration.zero));
      await tester.pumpAndSettle();
    }

    final deliverButton = find.widgetWithText(
      FilledButton,
      'Deliver to the share',
    );
    expect(
      tester.widget<FilledButton>(deliverButton).onPressed,
      isNull,
      reason: 'nothing picked yet',
    );

    await tap(find.text('mod.bg3  3'));
    await tap(find.text('Camera'));
    final row = find.ancestor(
      of: find.text('1.0'),
      matching: find.byType(ListTile),
    );
    await tap(find.descendant(of: row, matching: find.byType(Checkbox)));
    expect(find.text('mod.bg3 · Camera · 1.0'), findsOneWidget);

    await tap(deliverButton);
    final asked = client.asked.where((a) => a.method == 'deliver').single;
    expect(asked.args, {
      'manifests': [
        {'alg': camera10.alg, 'hex': camera10.hex},
      ],
      'layout': 'tree',
    });
    expect(find.textContaining('2 of 2 files written'), findsOneWidget);
  });

  testWidgets('the depot\'s view fits a phone', (tester) async {
    tester.view.physicalSize = const Size(400, 800);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final front = Front();
    await tester.runAsync(
      () => front.openOn(Depot(FakeClient({'kinds': golden('kinds')}))),
    );
    await tester.pumpWidget(KuriPub(front: front));
    await tester.pumpAndSettle();
    expect(find.text('Deliver to the share'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}

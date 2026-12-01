// What differs by platform: where the ticket comes from, how Kuri Link's
// library is loaded, and the harness's hooks. The web is the one platform so
// far; `platform_web.dart` replaces this file there.

import 'package:kuri_link/kuri_link.dart' show ExternalLibrary;

import '../front.dart';

/// The ticket the front end was opened with: null for none, empty for one
/// that came damaged.
String? takeTicket() => null;

Future<ExternalLibrary> loadLibrary() => throw UnsupportedError(
  'kuri-pub\'s front end builds for the web only, so far',
);

void exposeHooks(Front front, Future<void> ready, String? ticket) {}

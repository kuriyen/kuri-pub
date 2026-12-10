// What differs by platform: where the ticket comes from, how Kuri Link's
// library is loaded, what the server says the app is, reloading, and the
// harness's hooks. The web is the one platform so far; `platform_web.dart`
// replaces this file there.

import 'package:kuri_link/kuri_link.dart' show ExternalLibrary;

import '../front.dart';

/// The ticket the front end was opened with: null for none, empty for one
/// that came damaged.
String? takeTicket() => null;

Future<ExternalLibrary> loadLibrary() => throw UnsupportedError(
  'kuri-pub\'s front end builds for the web only, so far',
);

void exposeHooks(Front front, Future<void> ready, String? ticket) {}

/// What the page's server says this app is; null where nothing says.
Future<ThisApp?> readThisApp() async => null;

/// Loads the page again, into the version its server now serves.
void reloadPage() {}

/// Marks this tab to open Settings after it reloads.
void markReopen() {}

/// Whether this tab was marked to open Settings, clearing the mark.
bool takeReopen() => false;

/// The version the page's server serves now; null where it says nothing.
Future<String?> readServing() async => null;

/// Whether this browser last chose the dark theme; null where it never chose.
bool? readDarkMode() => null;

/// Remembers this browser's choice of theme.
void writeDarkMode(bool dark) {}

// The web half of `platform.dart`, chosen by a conditional export.

import 'dart:convert';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';

import 'package:kuri_link/kuri_link.dart';
import 'package:web/web.dart' as web;

import '../depot.dart';
import '../front.dart';

/// The ticket comes after the '#': a browser never sends that part to the
/// page's server, nor in a Referer. Read it once, then remove it from the
/// address bar and the history. A ticket cut or mistyped can hold a '%' that
/// is no escape: that is a damaged ticket, returned as empty.
String? takeTicket() {
  final hash = web.window.location.hash;
  if (hash.isEmpty) return null;
  web.window.history.replaceState(
    null,
    '',
    web.window.location.pathname + web.window.location.search,
  );
  try {
    final ticket = Uri.decodeComponent(hash.substring(1)).trim();
    return ticket.isEmpty ? null : ticket;
  } on ArgumentError {
    return '';
  }
}

/// What the page's server says this app is: `/.kuri/app.json`, served by
/// the server outside the version's files, so a version cannot change
/// which app or channel it claims. Null if it says nothing.
Future<ThisApp?> readThisApp() async {
  try {
    final r = await web.window
        .fetch('/.kuri/app.json'.toJS, web.RequestInit(cache: 'no-cache'))
        .toDart;
    if (!r.ok) return null;
    return ThisApp.parse(jsonDecode((await r.text().toDart).toDart));
  } catch (_) {
    return null;
  }
}

/// The version the page's server serves now: `/.kuri/serving.json`, which
/// its follower writes once it has swapped to a version. Null if the
/// server says nothing.
Future<String?> readServing() async {
  try {
    final r = await web.window
        .fetch('/.kuri/serving.json'.toJS, web.RequestInit(cache: 'no-store'))
        .toDart;
    if (!r.ok) return null;
    final json = jsonDecode((await r.text().toDart).toDart);
    return json is Map && json['version'] is String
        ? json['version'] as String
        : null;
  } catch (_) {
    return null;
  }
}

const _reopenKey = 'kuri-pub.reopen-settings';

/// Marks this tab to open Settings after it reloads: the tab's session
/// storage, which survives a reload and no other tab reads.
void markReopen() {
  try {
    web.window.sessionStorage.setItem(_reopenKey, '1');
  } catch (_) {}
}

/// Whether this tab was marked to open Settings, clearing the mark.
bool takeReopen() {
  try {
    final marked = web.window.sessionStorage.getItem(_reopenKey) == '1';
    web.window.sessionStorage.removeItem(_reopenKey);
    return marked;
  } catch (_) {
    return false;
  }
}

/// Loads the page again: its server now serves the new version.
void reloadPage() => web.window.location.reload();

/// The module `build.sh` writes from crates/kuri-pub-ffi.
Future<ExternalLibrary> loadLibrary() =>
    loadWebLibrary(root: 'pkg/kuri_pub_ffi');

JSAny? _js(Object? v) => v.jsify();

Map<String, Object?> _digest(Digest d) => d.toWire();

/// For tests driving the page: `window.kuriPub`, the same steps a person
/// takes, each resolving to plain data.
void exposeHooks(Front front, Future<void> ready, String? ticket) {
  JSPromise<JSAny?> run(Future<Object?> Function() f) => f().then(_js).toJS;

  Pick pickOf(JSObject o) {
    final m = o.dartify() as Map;
    return Pick(
      m['kind'] as String,
      m['name'] as String,
      m['version'] as String,
      Digest.of(m['manifest']),
    );
  }

  final api = JSObject()
    ..setProperty('ready'.toJS, ready.toJS)
    ..setProperty('ticketRead'.toJS, (ticket != null && ticket.isNotEmpty).toJS)
    ..setProperty('ticketDamaged'.toJS, (ticket == '').toJS)
    ..setProperty('href'.toJS, (() => web.window.location.href.toJS).toJS)
    ..setProperty('status'.toJS, (() => front.status.toJS).toJS)
    ..setProperty('resultText'.toJS, (() => front.result.toJS).toJS)
    ..setProperty(
      'showKinds'.toJS,
      (() => run(
        () async => [
          for (final k in await front.showKinds())
            {'kind': k.kind, 'names': k.names},
        ],
      )).toJS,
    )
    ..setProperty(
      'showNames'.toJS,
      ((JSString kind) => run(() async {
        final p = await front.showNames(kind.toDart);
        return {
          'items': [
            for (final i in p.items)
              {'name': i.name, 'versions': i.versions, 'channels': i.channels},
          ],
          'next': p.next,
        };
      })).toJS,
    )
    ..setProperty(
      'showVersions'.toJS,
      ((JSString name) => run(() async {
        final p = await front.showVersions(name.toDart);
        return {
          'items': [
            for (final i in p.items)
              {
                'version': i.version,
                'manifest': _digest(i.manifest),
                'published': i.published.millisecondsSinceEpoch,
              },
          ],
          'next': p.next,
        };
      })).toJS,
    )
    ..setProperty(
      'showDetail'.toJS,
      ((JSString kind, JSString name, JSString version) => run(() async {
        final m = await front.showDetail(
          kind.toDart,
          name.toDart,
          version.toDart,
        );
        return {
          'kind': m.kind,
          'name': m.name,
          'version': m.version,
          'digest': _digest(m.digest),
          'files': [
            for (final f in m.files) {'path': f.path, 'size': f.size},
          ],
          'deps': [
            for (final d in m.deps)
              {'kind': d.kind, 'name': d.name, 'req': d.req},
          ],
          'meta': m.meta,
          'list': m.isList,
        };
      })).toJS,
    )
    ..setProperty(
      'select'.toJS,
      ((JSObject pick, JSBoolean on) => front.select(
        pickOf(pick),
        on.toDart,
      )).toJS,
    )
    ..setProperty('clearSelected'.toJS, front.clearSelected.toJS)
    ..setProperty(
      'setLayout'.toJS,
      ((JSString layout) => front.setLayout(
        Layout.values.byName(layout.toDart),
      )).toJS,
    )
    ..setProperty(
      'deliver'.toJS,
      (() => run(
        () async => {
          'items': [
            for (final i in await front.deliver())
              {
                'kind': i.kind,
                'name': i.name,
                'version': i.version,
                'dir': i.dir,
                'files': i.files,
                'copied': i.copied,
                'bytes': i.bytes,
              },
          ],
        },
      )).toJS,
    );
  web.window.setProperty('kuriPub'.toJS, api);
}

const _darkKey = 'kuri-pub.dark';

/// Whether this browser last chose the dark theme; null where it never chose.
bool? readDarkMode() {
  try {
    return switch (web.window.localStorage.getItem(_darkKey)) {
      '1' => true,
      '0' => false,
      _ => null,
    };
  } catch (_) {
    return null; // storage refused, as in some private windows
  }
}

/// Remembers this browser's choice of theme.
void writeDarkMode(bool dark) {
  try {
    web.window.localStorage.setItem(_darkKey, dark ? '1' : '0');
  } catch (_) {}
}

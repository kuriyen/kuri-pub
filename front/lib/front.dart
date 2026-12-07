// What the front end shows and does, apart from how it is drawn: the screen
// and the harness's hooks both drive this.

import 'dart:async';

import 'package:flutter/foundation.dart';

import 'package:kuri_link/kuri_link.dart' show LinkClient, newKey;

import 'builder.dart';
import 'depot.dart';
import 'home.dart';

/// A version picked for delivery.
class Pick {
  const Pick(this.kind, this.name, this.version, this.manifest);
  final String kind;
  final String name;
  final String version;
  final Digest manifest;
}

/// One line of a conversation, as it is shown.
class ChatLine {
  const ChatLine(this.who, this.text);

  /// `you`, `agent`, `step`, `failed`, `candidate`, `kept`, or `error`.
  final String who;
  final String text;

  @override
  String toString() => '$who: $text';
}

/// A conversation with the builder on one version.
class Conversation {
  Conversation(this.kind, this.name, this.version);
  final String kind;
  final String name;
  final String version;
  final List<ChatLine> lines = [];
  final List<Candidate> candidates = [];

  /// Whether the builder's side is still open.
  bool open = true;

  /// Whether the person's side was ended: the builder finishes what it was
  /// asked, and is told nothing more.
  bool finished = false;

  final _done = Completer<void>();

  /// Done when the builder's side is.
  Future<void> get done => _done.future;

  void _close() {
    open = false;
    if (!_done.isCompleted) _done.complete();
  }

  /// The candidate kept, once one is.
  String? kept;
}

/// The channel people use; keeping a candidate moves it.
const stable = 'stable';

enum Phase {
  starting,
  unpaired,
  damagedTicket,
  pairing,
  connecting,
  ready,
  failed,
}

class Front extends ChangeNotifier {
  Phase phase = Phase.starting;
  String status = 'Starting…';
  bool statusIsError = false;

  Connection? _connection;
  Depot? _depot;
  Depot get depot => _depot!;

  /// The builder's client, once asked for; how to get it.
  LinkClient? _builder;
  Future<LinkClient> Function()? _reachBuilder;

  /// Starts on `depot` already open, as a test does with a fake one, and
  /// on `builder` if one is given.
  @visibleForTesting
  Future<void> openOn(Depot depot, {LinkClient? builder}) async {
    _depot = depot;
    _builder = builder;
    phase = Phase.ready;
    _say('Connected');
    await showKinds();
  }

  List<KindCount> kinds = const [];
  String? kind;
  List<NameEntry> names = [];
  String? namesNext;
  String? name;
  List<VersionEntry> versions = [];
  String? versionsNext;
  Manifest? detail;

  /// Picked versions, by manifest digest, in the order picked.
  final Map<Digest, Pick> selected = {};
  Layout layout = Layout.tree;
  bool delivering = false;
  String result = '';
  bool resultIsError = false;

  void _say(String text, {bool error = false}) {
    status = text;
    statusIsError = error;
    notifyListeners();
  }

  /// Pairs if a ticket came with the page, then connects with what is kept.
  /// `ticket` null means none came; empty means one came damaged.
  Future<void> open(String? ticket) async {
    try {
      final keep = await Keep.open();
      var key = keep.key;
      var home = keep.home;
      if (ticket != null && ticket.isEmpty) {
        phase = Phase.damagedTicket;
        _say(
          'The ticket after the # is damaged: copy it again, whole',
          error: true,
        );
        return;
      }
      if (ticket != null) {
        phase = Phase.pairing;
        _say('Pairing through the home\'s relay…');
        key ??= newKey();
        home = await pair(key, ticket);
        await keep.save(key, home);
      }
      if (key == null || home == null) {
        phase = Phase.unpaired;
        _say('Not paired');
        return;
      }
      phase = Phase.connecting;
      _say('Connecting…');
      _connection = await Connection.open(key, home);
      _depot = _connection!.depot;
      _reachBuilder = _connection!.builder;
      phase = Phase.ready;
      _say('Connected');
      await showKinds();
    } catch (e) {
      phase = Phase.failed;
      _say('$e', error: true);
      rethrow;
    }
  }

  Future<List<KindCount>> showKinds() async {
    kinds = await depot.kinds();
    notifyListeners();
    return kinds;
  }

  Future<Page<NameEntry>> showNames(String kind, {bool more = false}) async {
    final page = await depot.list(kind, after: more ? namesNext : null);
    if (!more || this.kind != kind) {
      names = [];
      name = null;
      versions = [];
      versionsNext = null;
      detail = null;
    }
    this.kind = kind;
    names = [...names, ...page.items];
    namesNext = page.next;
    notifyListeners();
    return page;
  }

  Future<Page<VersionEntry>> showVersions(
    String name, {
    bool more = false,
  }) async {
    final page = await depot.versions(
      kind!,
      name,
      after: more ? versionsNext : null,
    );
    if (!more || this.name != name) {
      versions = [];
      detail = null;
    }
    this.name = name;
    versions = [...versions, ...page.items];
    versionsNext = page.next;
    notifyListeners();
    return page;
  }

  Future<Manifest> showDetail(String kind, String name, String version) async {
    detail = await depot.manifest(kind, name, version);
    notifyListeners();
    return detail!;
  }

  void select(Pick pick, bool on) {
    if (on) {
      selected[pick.manifest] = pick;
    } else {
      selected.remove(pick.manifest);
    }
    notifyListeners();
  }

  void clearSelected() {
    selected.clear();
    notifyListeners();
  }

  void setLayout(Layout layout) {
    this.layout = layout;
    notifyListeners();
  }

  Conversation? conversation;
  Chat? _chat;

  /// The conversation's turns, one after another in the order asked: a
  /// second word must not go out while the first is still opening it.
  Future<void> _turns = Future.value();

  Future<T> _inTurn<T>(Future<T> Function() turn) {
    final next = _turns.then((_) => turn());
    _turns = next.then((_) {}, onError: (_) {});
    return next;
  }

  /// Says `words` to the builder about the version on screen, opening the
  /// conversation first if there is none on it. Whether they went out;
  /// why not is a line of the conversation.
  Future<bool> converse(String words) => _inTurn(() => _converse(words));

  Future<bool> _converse(String words) async {
    final m = detail;
    if (m == null || words.trim().isEmpty) return false;
    var c = conversation;
    final here =
        c != null && (c.kind, c.name, c.version) == (m.kind, m.name, m.version);
    if (here && c.open && c.finished) {
      c.lines.add(
        const ChatLine(
          'error',
          'The builder is finishing what it was asked; say more once it has',
        ),
      );
      notifyListeners();
      return false;
    }
    if (c == null || !c.open || !here) {
      // The builder holds one conversation at a time: the one before ends,
      // and the builder finishes it, before this one opens.
      if (c != null && c.open) {
        await _finish(c);
        await c.done;
      }
      c = Conversation(m.kind, m.name, m.version);
      conversation = c;
      notifyListeners();
      try {
        final builder = _builder ??= await _reachBuilder?.call();
        if (builder == null) throw StateError('no builder is reachable');
        _chat = await Chat.open(builder, m.kind, m.name, m.version);
      } catch (e) {
        c._close();
        c.lines.add(ChatLine('error', '$e'));
        notifyListeners();
        return false;
      }
      _follow(c, _chat!);
    }
    try {
      await _chat!.say(words);
    } catch (e) {
      c.lines.add(ChatLine('error', 'Not sent: $e'));
      notifyListeners();
      return false;
    }
    c.lines.add(ChatLine('you', words));
    notifyListeners();
    return true;
  }

  void _follow(Conversation c, Chat chat) {
    chat.events.listen(
      (e) {
        switch (e) {
          case Said(:final text):
            c.lines.add(ChatLine('agent', text));
          case Step(:final what):
            c.lines.add(ChatLine('step', what));
          case Failed(:final why):
            c.lines.add(ChatLine('failed', why));
          case Candidate():
            c.candidates.add(e);
            c.lines.add(ChatLine('candidate', '${e.version}, at ${e.channel}'));
        }
        notifyListeners();
      },
      onError: (Object e) {
        c.lines.add(ChatLine('error', '$e'));
        notifyListeners();
      },
      onDone: () {
        c._close();
        notifyListeners();
      },
    );
  }

  Future<void> _finish(Conversation c) async {
    if (c.finished) return;
    c.finished = true;
    notifyListeners();
    try {
      await _chat?.finish();
    } catch (e) {
      // The stream is broken: the conversation is over on both sides.
      c.lines.add(ChatLine('error', '$e'));
      c._close();
      notifyListeners();
    }
  }

  /// Ends the person's side: the builder finishes what it was asked.
  Future<void> endConversation() => _inTurn(() async {
    final c = conversation;
    if (c != null && c.open) await _finish(c);
  });

  /// Keeps `candidate`: moves `stable` to it, but only from where it was
  /// just seen, so a move someone else made meanwhile is not undone.
  Future<void> keep(Candidate candidate) async {
    final c = conversation;
    if (c == null) return;
    try {
      final at = await depot.onChannel(c.kind, c.name, stable);
      final moved = await depot.setChannel(
        c.kind,
        c.name,
        stable,
        candidate.version,
        expect: at?.seq ?? 0,
      );
      c.kept = candidate.version;
      c.lines.add(
        ChatLine(
          'kept',
          '$stable: ${moved.previous ?? 'nothing'} → ${candidate.version}',
        ),
      );
    } on DepotFault catch (f) {
      c.lines.add(
        ChatLine(
          'error',
          f.code == 'channel_moved'
              ? '$stable moved meanwhile; look at it again before keeping'
              : '$f',
        ),
      );
    } catch (e) {
      // Not the depot's answer: the gateway's refusal (a page paired
      // read-only), or the connection.
      c.lines.add(ChatLine('error', 'Not kept: $e'));
    }
    notifyListeners();
  }

  Future<List<Delivered>> deliver() async {
    delivering = true;
    result = 'Delivering…';
    resultIsError = false;
    notifyListeners();
    try {
      final items = await depot.deliver([...selected.keys], layout);
      result = items
          .map(
            (i) =>
                '${i.kind} ${i.name} ${i.version} in ${i.dir}: '
                '${i.copied} of ${i.files} files written (${size(i.bytes)})',
          )
          .join('\n');
      return items;
    } catch (e) {
      result = '$e';
      resultIsError = true;
      rethrow;
    } finally {
      delivering = false;
      notifyListeners();
    }
  }
}

String size(int n) => n < 1024
    ? '$n B'
    : n < 1 << 20
    ? '${(n / 1024).toStringAsFixed(1)} KiB'
    : n < 1 << 30
    ? '${(n / (1 << 20)).toStringAsFixed(1)} MiB'
    : '${(n / (1 << 30)).toStringAsFixed(1)} GiB';

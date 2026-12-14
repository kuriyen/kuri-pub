// What the front end shows and does, apart from how it is drawn: the screen
// and the harness's hooks both drive this.

import 'dart:async';

import 'package:flutter/foundation.dart';

import 'package:kuri_link/kuri_link.dart'
    show FaultCode, LinkClient, LinkError, PeerAddr, newKey;

import 'builder.dart';
import 'depot.dart';
import 'download.dart';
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

  /// `you`, `agent`, `step`, `failed`, `live`, `candidate`, `undone`, or
  /// `error`.
  final String who;
  final String text;

  @override
  String toString() => '$who: $text';
}

/// The app this page is, as the server that serves it says: the name the
/// depot keeps it under and the channel the server follows. Asking for a
/// change is offered only when the server says it.
class ThisApp {
  const ThisApp(this.kind, this.name, this.channel);
  final String kind;
  final String name;
  final String channel;

  /// Reads the server's `{kind, name, channel}`; null if it is not that.
  static ThisApp? parse(Object? json) => switch (json) {
    {
      'kind': final String kind,
      'name': final String name,
      'channel': final String channel,
    } =>
      ThisApp(kind, name, channel),
    _ => null,
  };
}

/// A conversation with the builder about this app.
class Conversation {
  final List<ChatLine> lines = [];

  /// The version the app is now at, once a change has moved it.
  String? live;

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
}

enum Phase {
  starting,
  unpaired,
  damagedTicket,
  staleTicket,
  pairing,
  connecting,
  ready,
  failed,
}

class Front extends ChangeNotifier {
  Phase phase = Phase.starting;
  String status = 'Starting…';
  bool statusIsError = false;

  /// What the person should know beyond [status], too long for the bar it
  /// sits in: why a link did not pair, and what to do. Shown in the page.
  String? notice;

  Connection? _connection;
  Depot? _depot;
  Depot get depot => _depot!;

  /// The builder's client, once asked for; how to get it.
  LinkClient? _builder;
  Future<LinkClient> Function(String kind, String name)? _reachBuilder;

  /// How to reach the home's library, once the page is connected; none
  /// where the page has no connection of its own, as in a test.
  Future<LinkClient> Function()? reachLibrary;

  /// This app, when its server says what it is; asking for a change is
  /// offered only then.
  ThisApp? app;

  /// What the page does once a change is live: reload into it. The page
  /// sets it; a test counts.
  void Function() reload = () {};

  /// How long "updated" shows before the reload.
  Duration reloadAfter = const Duration(milliseconds: 1500);

  /// The version the page's server serves now, as it says; null where it
  /// says nothing. The page sets it; a test answers it.
  Future<String?> Function() serving = () async => null;

  /// How often, and how long at most, to ask [serving] for a change that
  /// is live in the depot before the server serves it.
  Duration servingEvery = const Duration(seconds: 2);
  Duration servingPatience = const Duration(minutes: 3);

  /// Whether Settings should open once the page is ready: it was open
  /// when the page reloaded into a change.
  bool reopenSettings = false;

  /// Marks this tab, not the others of the origin, to open Settings after
  /// the reload; and reads and clears the mark. The page sets them.
  void Function() markReopen = () {};
  bool Function() takeReopen = () => false;

  /// Which wait for the server is the current one: a later change, or an
  /// Undo, makes every earlier wait give up without reloading.
  int _going = 0;

  /// How the page redeems a ticket, and opens the depot once paired:
  /// [pair] and [Connection.open], or a test's stand-ins.
  Future<PeerAddr> Function(Uint8List key, String ticket) pairWith = pair;
  Future<Connection> Function(Uint8List key, PeerAddr home) connectWith =
      Connection.open;

  /// How long pairing waits before it says the ticket may be stale, and
  /// how long at most before it gives up on it. The relay refuses the
  /// temporary key of a ticket that is out of date, and that refusal
  /// reaches the page as no answer at all, so only a deadline tells it
  /// apart from a home that is slow.
  Duration pairingSlow = const Duration(seconds: 15);
  Duration pairingPatience = const Duration(seconds: 45);

  Keep? _keep;

  /// Which ticket is the latest the page tried: a late answer to an
  /// earlier one is not taken.
  int _pairings = 0;

  /// The last change made from this page to this app, which Undo takes
  /// back; null if it was made to another app or channel.
  Change? get lastChange {
    final change = _keep?.lastChange, app = this.app;
    if (change == null || app == null) return null;
    return (change.kind, change.name, change.channel) ==
            (app.kind, app.name, app.channel)
        ? change
        : null;
  }

  /// Starts on `depot` already open, as a test does with a fake one, and
  /// on `builder` if one is given, or reaching one through `reachBuilder`.
  @visibleForTesting
  Future<void> openOn(
    Depot depot, {
    LinkClient? builder,
    Future<LinkClient> Function(String kind, String name)? reachBuilder,
    ThisApp? app,
    Keep? keep,
  }) async {
    _depot = depot;
    _builder = builder;
    _reachBuilder = reachBuilder;
    this.app = app;
    _keep = keep;
    await _recall();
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

  /// The files of apps downloaded to this device, or on their way.
  final downloads = Downloads();

  /// Picked versions, by manifest digest, in the order picked.
  final Map<Digest, Pick> selected = {};
  Layout layout = Layout.tree;
  bool delivering = false;
  String result = '';
  bool resultIsError = false;

  void _say(String text, {bool error = false, String? notice}) {
    status = text;
    statusIsError = error;
    this.notice = notice;
    notifyListeners();
  }

  /// Pairs if a ticket came with the page, then connects with what is kept.
  /// `ticket` null means none came; empty means one came damaged.
  Future<void> open(String? ticket, {ThisApp? app}) async {
    this.app = app;
    try {
      final keep = _keep = await Keep.open();
      await _recall();
      var key = keep.key;
      var home = keep.home;
      if (ticket != null && ticket.isEmpty) {
        _damaged();
        return;
      }
      if (ticket != null) {
        final attempt = ++_pairings;
        phase = Phase.pairing;
        _say('Pairing through the home\'s relay…');
        final mine = key ?? newKey();
        final ({PeerAddr? home, String? stale, Future<PeerAddr>? late})
        redeemed;
        try {
          redeemed = await _redeem(mine, ticket);
        } on DamagedTicket {
          _damaged();
          return;
        }
        if (redeemed case (home: final PeerAddr paired, stale: _, late: _)) {
          key = mine;
          home = paired;
          await keep.save(mine, paired);
        } else if (key == null || home == null) {
          phase = Phase.staleTicket;
          _say('Not paired', error: true, notice: redeemed.stale);
          if (redeemed.late case final late?) {
            unawaited(_takeLate(attempt, mine, late));
          }
          return;
        }
        // Paired already: the stale ticket changes nothing, and the page
        // goes on with the pairing it keeps.
      }
      if (key == null || home == null) {
        phase = Phase.unpaired;
        _say('Not paired');
        return;
      }
      await _connect(key, home);
    } catch (e) {
      phase = Phase.failed;
      _say('$e', error: true);
      rethrow;
    }
  }

  Future<void> _connect(Uint8List key, PeerAddr home) async {
    phase = Phase.connecting;
    _say('Connecting…');
    _connection = await connectWith(key, home);
    _depot = _connection!.depot;
    _reachBuilder = _connection!.builder;
    reachLibrary = _connection!.library;
    phase = Phase.ready;
    _say('Connected');
    await showKinds();
  }

  /// A pairing the page gave up on that the home answers after all. The
  /// ticket is spent by then, so the page keeps what it paired and goes
  /// on as if it had come in time, unless it has moved on since: another
  /// ticket tried here, or a pairing kept since by this tab or another
  /// (opening a new link in a new tab is the usual next step), stands.
  Future<void> _takeLate(
    int attempt,
    Uint8List key,
    Future<PeerAddr> late,
  ) async {
    final PeerAddr home;
    try {
      home = await late;
    } catch (_) {
      return;
    }
    bool current() => attempt == _pairings && phase == Phase.staleTicket;
    if (!current()) return;
    final keep = _keep!;
    try {
      await keep.reload();
      if (!current() || keep.home != null) return;
      await keep.save(key, home);
      await _connect(key, home);
    } catch (e) {
      phase = Phase.failed;
      _say('$e', error: true);
    }
  }

  void _damaged() {
    phase = Phase.damagedTicket;
    _say(
      'The ticket after the # is damaged: copy it again, whole',
      error: true,
    );
  }

  static const _once = 'A link pairs once, within 10 minutes of being made';

  static const _waiting =
      'No answer from the home through its relay yet. $_once…';

  static const _staleOrOff =
      'No answer from the home through its relay. $_once: if this one is '
      'older, or was used already, ask for a new one. If it is new, the '
      'home may be off.';

  /// Redeems `ticket` for `key`: the home's address, or, for a ticket
  /// the home refused or never answered, why it is no good, to show, and
  /// the pairing still under way if it was only given up on. Other errors
  /// go up as they are.
  Future<({PeerAddr? home, String? stale, Future<PeerAddr>? late})> _redeem(
    Uint8List key,
    String ticket,
  ) async {
    final slow = Timer(pairingSlow, () {
      if (phase == Phase.pairing) _say(status, notice: _waiting);
    });
    // Future.sync: a pairing that throws at once is caught below as well.
    final attempt = Future.sync(() => pairWith(key, ticket));
    try {
      return (
        home: await attempt.timeout(pairingPatience),
        stale: null,
        late: null,
      );
    } on TimeoutException {
      return (home: null, stale: _staleOrOff, late: attempt);
    } on LinkError catch (e) {
      if (e.fault == FaultCode.denied) {
        return (
          home: null,
          stale:
              'The home refused this link: it was used already, is more '
              'than 10 minutes old, or was withdrawn. Ask for a new one.',
          late: null,
        );
      }
      // Never answered (no way through, or a stream that broke): the same,
      // to the person, as running out of patience. The text was read as a
      // ticket before, so it is not a damaged one.
      if (e.fault == null) {
        return (home: null, stale: _staleOrOff, late: null);
      }
      rethrow;
    } finally {
      slow.cancel();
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

  /// Says `words` to the builder about this app, opening the conversation
  /// first if none is open. Whether they went out; why not is a line of
  /// the conversation.
  Future<bool> converse(String words) => _inTurn(() => _converse(words));

  Future<bool> _converse(String words) async {
    final app = this.app;
    if (app == null || words.trim().isEmpty) return false;
    var c = conversation;
    if (c != null && c.open && c.finished) {
      c.lines.add(
        const ChatLine(
          'error',
          'The builder is finishing what it was asked; say more once it has',
        ),
      );
      notifyListeners();
      return false;
    }
    if (c == null || !c.open) {
      final lines = c?.lines ?? [];
      c = Conversation()..lines.addAll(lines);
      conversation = c;
      notifyListeners();
      try {
        final builder = _builder ??= await _reachBuilder?.call(
          app.kind,
          app.name,
        );
        if (builder == null) throw StateError('no builder is reachable');
        _chat = await Chat.open(builder, app.kind, app.name, app.channel);
      } catch (e) {
        c._close();
        c.lines.add(ChatLine('error', notPairedFor(e, app.name) ?? '$e'));
        notifyListeners();
        return false;
      }
      _follow(c, _chat!, app);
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

  void _follow(Conversation c, Chat chat, ThisApp app) {
    chat.events.listen(
      (e) {
        switch (e) {
          case Said(:final text):
            c.lines.add(ChatLine('agent', text));
          case Step(:final what):
            c.lines.add(ChatLine('step', what));
          case Failed(:final why):
            c.lines.add(ChatLine('failed', why));
          case Candidate(:final channel) when channel == app.channel:
            _live(c, app, e);
          case Candidate():
            // A builder that moved some other channel: nothing here changed.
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

  /// The app moved to the candidate: say so, remember how to undo it, as
  /// the builder says the channel moved, and reload. A change that cannot
  /// be remembered still reloads; it just has no Undo.
  void _live(Conversation c, ThisApp app, Candidate e) {
    c.live = e.version;
    c.lines.add(const ChatLine('step', 'done; the server is switching to it'));
    final (from, seq) = (e.previous, e.seq);
    unawaited(() async {
      try {
        await _keep?.setLastChange(
          from == null || seq == null
              ? null
              : Change(app.kind, app.name, app.channel, from, e.version, seq),
        );
      } catch (_) {
        // No Undo for this change; the page still shows it.
      }
      final mine = ++_going;
      if (!await _whenServed(e.version, mine)) return;
      c.lines.add(const ChatLine('live', 'Done. Loading the new version…'));
      notifyListeners();
      await _reload();
    }());
  }

  /// Waits until the page's server serves `version`: the depot moves first,
  /// and the server follows it a little later. A server that says nothing
  /// is given [reloadAfter]; one that has not followed within
  /// [servingPatience] is reloaded anyway.
  ///
  /// Whether the page should reload now: false once a later wait, `mine`
  /// no longer being the current one, has taken over.
  Future<bool> _whenServed(String version, int mine) async {
    final until = DateTime.now().add(servingPatience);
    while (true) {
      final left = until.difference(DateTime.now());
      String? now;
      try {
        now = await serving().timeout(left.isNegative ? Duration.zero : left);
      } on TimeoutException {
        return mine == _going;
      } catch (_) {
        now = null;
      }
      if (mine != _going) return false;
      if (now == null) {
        await Future<void>.delayed(reloadAfter);
        return mine == _going;
      }
      if (now == version || DateTime.now().isAfter(until)) return true;
      await Future<void>.delayed(servingEvery);
    }
  }

  /// Reloads, with Settings to open again afterwards.
  Future<void> _reload() async {
    try {
      await _saveHistory();
      markReopen();
    } catch (_) {
      // The page reloads to its first screen instead.
    }
    reload();
  }

  /// Takes up what was said about this app before the page last loaded.
  Future<void> _recall() async {
    final app = this.app, keep = _keep;
    if (app == null || keep == null) return;
    try {
      final lines = keep.history(app.kind, app.name, app.channel);
      if (lines.isNotEmpty) {
        conversation = Conversation()
          ..lines.addAll([for (final (who, text) in lines) ChatLine(who, text)])
          .._close();
      }
      reopenSettings = takeReopen();
    } catch (_) {
      // Nothing recalled: the page starts as if new.
    }
  }

  Future<void> _saveHistory() async {
    final app = this.app, c = conversation;
    if (app == null || c == null) return;
    await _keep?.setHistory(app.kind, app.name, app.channel, [
      for (final l in c.lines) (l.who, l.text),
    ]);
  }

  @override
  void notifyListeners() {
    unawaited(_saveHistory().catchError((_) {}));
    super.notifyListeners();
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

  /// What Undo last said, if it failed.
  String? undoError;

  /// Takes back the last change: moves the app's channel back to the
  /// version it replaced, but only from the position the change left it
  /// at, so a move made since, by anyone, is not undone. Then reloads.
  Future<bool> undo() async {
    final change = lastChange;
    if (change == null) return false;
    undoError = null;
    try {
      // The builder made the change, and only it takes it back: a page's
      // pairing may not move channels.
      final builder = _builder ??= await _reachBuilder?.call(
        change.kind,
        change.name,
      );
      if (builder == null) throw StateError('no builder is reachable');
      await undoThrough(
        builder,
        kind: change.kind,
        name: change.name,
        channel: change.channel,
        from: change.to,
        to: change.from,
        expect: change.seq,
      );
      await _forget(change);
      conversation?.lines.add(
        ChatLine('live', 'Undone: back to ${change.from}. Loading it…'),
      );
      final mine = ++_going;
      if (await _whenServed(change.from, mine)) await _reload();
      return true;
    } on DepotFault catch (f) {
      if (f.code == 'channel_moved') {
        undoError = 'The app changed since: nothing undone';
        await _forget(change);
      } else if (f.code == 'not_found') {
        undoError = 'This change is not the last one made: nothing undone';
        await _forget(change);
      } else {
        undoError = '$f';
      }
    } catch (e) {
      // Not the builder's answer: the gateway's refusal (a page paired
      // without this app's builder), or the connection.
      undoError = notPairedFor(e, change.name) ?? 'Not undone: $e';
    } finally {
      notifyListeners();
    }
    return false;
  }

  /// What to tell the person when the builder for `name` will not take
  /// this page's request, as words about pairing rather than the wire's
  /// code: the gateway refuses a page whose pairing lacks that app's
  /// builder (`denied`). Null for anything else, bad arguments included:
  /// the page asks each builder about its own app only, so the builder's
  /// refusal of one about another app never comes from it, and a request
  /// the builder could not read is no matter of pairing.
  @visibleForTesting
  static String? notPairedFor(Object e, String name) {
    if (e is! LinkError) return null;
    if (e.fault != FaultCode.denied) return null;
    return 'This page may not ask for changes to $name: its pairing does '
        'not include $name\'s builder. Pair it again with a link made for '
        '$name.';
  }

  /// Forgets `change`, unless another tab has kept a newer one since.
  Future<void> _forget(Change change) async {
    try {
      if (_keep?.lastChange == change) await _keep?.setLastChange(null);
    } catch (_) {
      // Undo would be refused again, with the same reason.
    }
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

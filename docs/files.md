# The services where the files are (proposed)

Two of pub's services change files: the depot, which keeps what pub publishes, and the drive. Both run on the machine that has the files, since a change made over NFS or SMB cannot be made safely (setup.md, "The machines"). That may be the install machine, or a NAS that is too old or too small for containers.

`kuri-pub-files` runs them there. It is one static binary, which the installer puts on that machine and has started at every boot. The home's setup then starts and stops the services through it, over Kuri Link, so nothing after the install needs a shell on that machine.

## What setup may ask

On the Kuri Link app `pub-files` (`kuri_pub::files` is this in code):

| Method | Args | Answers |
|---|---|---|
| `call services` | none | `[Standing]`: how each service this machine can run stands |
| `call start` | `{service, ticket}` | `Standing`, once the service has paired with the gateway by that back end's ticket, or could not |
| `call stop` | `{service}` | `Standing`: the service has ended, and its pairing is dropped |

`Standing` is `{service, paired: bool, key?, up: bool, said?: [text]}`:
- `paired`: it has a pairing with the gateway. Such a service runs, after a restart of the machine too, until it is stopped.
- `key`: what the gateway knows it by, as long as it is paired.
- `up`: its process is there now.
- `said`: its last 20 lines, for a person who wants to know why it does not run.

**Only setup.** All three are service methods for `setup` (setup.md, "Kinds of method"). A device has none of them, an owner's neither: an owner adds a service on the setup page.

**A call names a service and nothing else.** Which services there are, which folders each has and which user it runs as are in the configuration on that machine, which the installer wrote from what the owner agreed to. So whoever took setup over could stop the depot. They could not have a service serve a folder it was not given.

**Adding a service:** setup has the gateway issue a back end's ticket, and calls `start` with it. An answer with `paired: false` is no fault of the call's: `said` has the reason, and nothing is left of the attempt.

**Removing one**, in this order:
1. Setup asks `services` for its `key`, and unpairs that key at the gateway.
2. Setup calls `stop`.

The other way round the key is lost, and the gateway refuses the next one: an app belongs to the back end that registered it first, until that one is unpaired. What the service keeps besides its pairing stays where it is, the depot's store or the drive's list of places, and so do the files it serves. A drive that is added again has the places it had.

Faults are kuri-pub's `code: detail`:
- `not_found`: this machine runs no service of that name.
- `conflict`: it has a pairing already. Remove it first.
- `bad_name`: what was sent is no ticket, or the arguments have a field that is not known.
- `storage`: the program's own folder cannot be read or written.
- `read_only`: someone other than setup asked.

## How a service runs

**Each is a process of its own**, with a key and a pairing of its own. So one that fails takes no other with it, and removing one unpairs only that one.

**As a user of its own**, where the program runs as root and the configuration names one. The process takes that user on before it does anything else, with the groups the machine has it in, as a login would, and sees that nothing of root's is left. If it cannot, it does not run. A `user` that is root is refused. Without a `user` it runs as the program's own.

**It is started again when it ends**, after 1 second, then after twice as long each time it ends soon again, up to a minute. A stop in the middle loses nothing: the depot survives it as it survives a power cut.

**It does not outlive the program.** A service notices when the program that started it is gone, however it went, and ends by itself. Otherwise the store would stay locked and the next depot could not open it.

**There is one record of what runs.** A service with a pairing runs, one without does not. Nothing else says so, and so nothing can say otherwise.

## Setting it up

The installer does this (setup.md, "The first install"), and it can be done by hand. The configuration:

```toml
# files.toml
state = "/var/lib/kuri-pub-files"

[depot]
store = "/srv/pub/store"
share = "/srv/pub/mods"
user = "pub-depot"

[drive]
roots = ["/srv", "/mnt/usb"]
user = "pub-drive"
```

- `state` has the program's own key in `own/`, and each service's in a folder of its name, open to that service alone. The program makes it, and refuses one that is another user's or that others can look into, and an `own/` like that too: whoever could change what is in there could have this program do what they like.
- `store` is the depot's, `share` where it delivers versions to (contract.md §3). Without a `share` nothing is delivered. The user in `user` has to be able to write both; the program does not change whose a folder is that was there before it.
- The state, the store and the share are to be apart: none is, holds or is inside another. The whole home reads the share, so a key in it would be no key, and a store in it would show everyone the candidates made for one person.
- `roots` are the folders the home's owners may share from. The drive shares nothing for being given one: an owner picks folders in them, in the app, and says who reads and who changes each (drive.md, "Places"). So write here all that may ever be shared, though the home adds the drive later, or adding it would take a hand on this machine. The user in `user` has to be able to read those folders, and to change those that are changed through the drive, mostly by a group.
- `max_file_gib` is the largest file the drive takes, 64 if it is not said.
- Each `user` is made beforehand, with what the machine has for that. On a NAS that is its settings: it may put back what was written in `/etc/passwd` by hand. Where the program runs as root, name one for each service: one without a `user` is root's as well, and `prepare` says so.
  - The user and its groups are those of `/etc/passwd` and `/etc/group`. A machine that has its accounts from elsewhere too, from LDAP or an Active Directory, does not have those there. A user from there is refused. A local user's group from there is not, and nothing says that it is missing but what `prepare` finds the user can open. Give such a service a user and groups of the machine's own.
- Every path is written whole, from `/`. A key the file does not know is refused.
- Put the file in a folder of its own, with the program: `/opt/kuri-pub-files`, say. Only root may be able to write there, and to the folders above it: at every boot root runs what is in it. A folder on a NAS's data disk often is a group's to change, and the drive's user may be in that group.
  - Where root runs the program, it sees to this itself. `prepare`, `unit`, `script`, `update` and the program as it starts refuse a program or a configuration that others can change, and name the file or the folder. As in `/tmp`, a folder above them may be everyone's if each can move only what is their own there.
  - It goes by whose a file is and by its mode. Whoever is let in by a NAS's own lists of rights, or is in root's group, it does not see.
- The program reads the file as it starts, so start it again after a change.

**What the drive keeps out is not written**, since whoever writes the file would have to know it. The program tells the drive to keep out the state, with every service's folder in it, the depot's store, the share, and the folders that this file and the program itself are in. Whoever could change a file there could pass for a service, or have the program run what they like. They may be in a root: no place may meet them, and no owner is shown them. A root inside one of them is refused, since no place could ever be made in it. While one of them is not there, as when its disk is not mounted, every place of the drive's is closed (drive.md, "How folders are told apart").

All of these are best on the machine's own disks, the program too. In a container the program mostly comes with the image, which is on a union of disks, and the home's folders are on volumes. The drive then cannot tell the two apart, and `prepare` says so and fails. Put the program, its file and the state on a volume as well.

Then, in this order:

```sh
kuri-pub-files prepare files.toml
kuri-pub-files publish files.toml app kuri-pub 1.0 page/tree page/out stable
```

1. **`prepare`** makes the folders that are not there, each for its service's user, and has each service try all of its own as that user: write a file, sync it, lock it, rename it. It names every folder where that fails. It changes nothing that is there, so it can be run again.
   - It does not make the folder a store or a share is to be in. Where a disk is not mounted, or a name is mistyped, that would be made as well, and filled in the wrong place.
   - It gives a folder to a service's user only if it made that folder itself in the same moment. What has the name already stays whose it was, a link too, wherever it leads. So the folder a store or a share is to be in may be one that others can write to.
   - The folders above that one may not, unless each there can move only what is their own, as in `/tmp`: whoever could turn the way elsewhere would have root make a folder where nobody meant one. `prepare` then names the folder that others can change and makes nothing. Make the store or the share by hand, for the service's user, and run it again.
   - It refuses a folder that comes from another machine over NFS or SMB. This program belongs on that machine.
   - In the drive's roots, which are the home's, it writes nothing. It says of the folders in each which the drive's user can read and change, which only read, and which not open: `drive: the root /srv: it can read and change family, films; only read photos; not open lost+found`. It fails if a root is not there, if that user can open nothing in it, or if no folder in it could ever be shared, since the drive could not tell it from one it keeps out (drive.md, "How folders are told apart"). What should be otherwise is put right now, while there is a hand on this machine.
2. **`publish`** puts a first version in the depot's store before the depot runs: the page, from the release, with the source it was built from, so that a builder can change it. It points the channel to it, unless that points somewhere already. The service's own user does it, who has to be able to read both folders. Done as root, it would leave files the depot could not write to.
3. **A ticket** from the gateway's `pair back-end` goes to `state/own/gateway.ticket`. The program pairs with it as it first starts, removes it, and needs none again.
4. **Have it started at boot**, and now, as below. `kuri-pub-files files.toml` starts it by hand, to see what it says.

**Which folder a share is.** `kuri-pub-files mark FOLDER` leaves a small file with a random name and a random text in it, and prints both. The other machine looks for it through the share, and only the folder that was meant has it. `kuri-pub-files unmark FOLDER NAME` removes it. A mark that nobody came back for goes with the next one.

It needs Linux, from 3.10 on, with `/proc` mounted, and neither a container nor a package.

### Starting at boot

The program prints what the machine needs for that, with its own paths in it. Both kinds start it again when it ends by itself.

**With systemd**, which is where `/run/systemd/system` is there:

```sh
kuri-pub-files unit files.toml >/etc/systemd/system/kuri-pub-files.service
systemctl daemon-reload
systemctl enable --now kuri-pub-files
```

**Without it**, as on many an old NAS, put the script beside the program, start it, and have the machine start it at boot:

```sh
kuri-pub-files script files.toml >/opt/kuri-pub-files/start.sh
chmod 755 /opt/kuri-pub-files/start.sh
/opt/kuri-pub-files/start.sh start
```

| The machine | What starts the script at boot |
|---|---|
| has `/etc/init.d` and `/etc/rc2.d` | copy it to `/etc/init.d/kuri-pub-files`, then `update-rc.d kuri-pub-files defaults`, or `chkconfig --add kuri-pub-files` |
| has `/etc/init.d/rcS`, as with BusyBox | copy it to `/etc/init.d/S99kuri-pub-files` |
| a Synology NAS before DSM 7 (later ones have systemd) | copy it to `/usr/local/etc/rc.d/kuri-pub-files.sh`, root's own, or make a triggered task in its Task Scheduler: at boot-up, as root, `/opt/kuri-pub-files/start.sh start` |
| a QNAP NAS | that same line in its `autorun.sh`, with "Run user defined startup processes" turned on in its settings |
| anything with cron, and without root too | `@reboot /opt/kuri-pub-files/start.sh start`, in `crontab -e` |

The script takes `start`, `stop`, `restart` and `status`. What the program says is in `state/own/log`, and with systemd in the journal. A log over a megabyte becomes `log.old` the next time the script starts the program.

These places are their makers' to change. So after the next boot see that it runs: `kuri-pub-files status files.toml` says how it and each service stand, and fails if it does not run.

A NAS may put its system's folders back as they were when it is updated. Keep the program, the configuration and the state on its data disk, in a folder of their own, and after such an update only the last step is to be done again.

## A newer version of the program

```sh
kuri-pub-files update files.toml /opt/kuri-pub-files/newer
```

This puts the program at `/opt/kuri-pub-files/newer` in the place of the one that runs, keeps that one, and goes back to it by itself if the newer one does not come up. The program that runs sees to all of it, so it does not matter if whoever asked is cut off. It runs the newer one as its own user, mostly root. So put that where only root can write: from anywhere else root's program does not take it.

1. The newer one is copied beside the one that runs, and has to read the configuration. If it cannot, that is all: nothing was stopped.
2. The one that runs ends its services, and starts the newer one in its place.
3. The newer one has to do all that the one before did: be registered with the gateway, and have every service registered that was. It has 120 seconds for that, or as many as are written after its path, and has to go on doing it for 5 more.
4. Then it is given the name, and the one before is `kuri-pub-files.old` beside it. Otherwise the one before starts its services again. The command says which, with the last the newer one said, and fails in the second case.

The services are away meanwhile, for about a quarter of a minute if all goes well. An upload to the drive that is broken off begins again.

The newer one gets the name only after it has worked. So a machine that goes off in the middle starts the one before or the newer one, and never half of one. It may leave a `kuri-pub-files.new` or a `kuri-pub-files.old.next` there, which nothing starts and the next update takes away.

While the newer one is tried, the script's `stop` is refused and says so: ask again in a minute. `systemctl stop`, and a machine that shuts down, end both.

To go back later, `kuri-pub-files update files.toml /opt/kuri-pub-files/kuri-pub-files.old`.

What goes back is the program, not what the newer one wrote meanwhile. So a version that keeps its state or the store in another form has to leave them readable to the one before.

Only root can ask for this, or the user the program runs as, on this machine. A program that does not run gives its place to none: put the other where it is, and start it.

## Not yet

- **Another root later.** Which folders there may be is written on this machine alone, so a disk that is added after the install takes the installer again.
- **An update through setup.** It needs the newer program to be signed, and the one that runs to check that. Setup can start and stop services today and nothing more. If it could have any program run here, whoever took setup over would have the whole machine.

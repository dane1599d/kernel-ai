needed-by: The first release from main (a person with two Kernel AI disks in one computer)
decision: A start uses the partitions of the disk it came from; files may come from another disk, the system slots never do
---
The kernel takes `kai-data` and `kai-cache` from the disk the computer started from, else from the first other disk that has one, since a build from source keeps its files on a disk of their own. It takes the slots only from the disk it started from: Limine starts a slot from its own disk, so an update written to another disk would never run. `diskmap::chosen` decides.

Limine names that disk by the id in its partition table. The limine 0.6.5 crate's file record is laid out differently from Limine's: it lacks an unused word, and the order of its id's fields is not fixed. So the kernel reads the id at its own offset, 64 bytes in (`slot_volume::boot_disk`). If Limine names none, the kernel takes the only disk with a `kai-r`.

With two disks of one id the kernel cannot know which it started from. It then uses no slots, and the first `kai-data` found. An installed system still starts but takes no update, and a first start stays in recovery, until one of the two disks is taken out. So `release-image` makes the id from `release/seq`: disks of two releases differ, and two builds of a commit are still the same bytes. Two disks written from one release's image share an id, unless one was built with `--image-id`.

---
title: "Observe changes with COV"
description: "Use finite subscriptions and understand what a notification does and does not prove."
---

Change of Value (COV) subscriptions can notify a client about selected property changes. This is an observation workflow, but it creates subscription state on the remote device. Obtain authorization and use a bounded lifetime.

## Watch one object

```sh
bacnet subscribe 192.168.1.100 ai:1 --lifetime 300
```

Use a known device and an object that supports the requested COV behavior. The lifetime is measured in seconds. The CLI watches for notifications, renews the subscription while it watches, and cancels it when it stops (Ctrl+C, or SIGTERM on Unix). The finite lifetime (300 seconds by default) bounds a subscription whose cancellation is lost, for example when the process is killed. `--lifetime 0` asks for one that never expires and stays after the CLI exits; it needs `--allow-write`.

## Read first, then subscribe

An initial property read establishes a baseline and gives useful context when no change notification arrives. Lack of notification is not proof that the network is broken or that the underlying value has remained exactly constant; investigate the object's COV behavior and increment as well as the notification delivery path.

## Python lifecycle

The Python client exposes `subscribe_cov`, `unsubscribe_cov`, and `cov_notifications()`. An application needs to coordinate subscribing, consuming notifications, renewing finite subscriptions where appropriate, and unsubscribing during orderly shutdown.

`cov_notifications()` yields both kinds of notification in the order they arrive: a `CovNotification` about one object, from `subscribe_cov` or `subscribe_cov_property`, and a `CovNotificationMultiple` about several, from `subscribe_cov_property_multiple`. Each has a `kind` field, `"object"` or `"multiple"`, so one loop can tell them apart. The Rust client's stream does the same with `CovEvent`.

Use an explicit subscriber process identifier and keep the client alive while consuming events. Avoid copying a permanent subscription into a short-lived experiment. The API distinguishes confirmed and unconfirmed delivery; neither replaces application-level freshness checks or historian requirements.

## A working read is not a working notification path

A reply to a direct read and a later notification can exercise different address, lifetime, and firewall conditions. Recheck remote subscription state, the client's advertised/reachable endpoint, device support, and whether the process has restarted.

## Where another device may take the address

A watch of the high-level client (`device.watch(["ai:1"])` in Python, `Client::watch` in Rust) subscribes, renews and polls for you. Made for an address, it takes the device that is there when it starts, whichever that is. From the next release it can name the device as well: `device.watch(["ai:1"], instance=1234)` in Python, `device.point("ai:1")?.exactly(1234)?` in Rust.

Such a watch takes values from device 1234 at that address only. Each read also asks the device to confirm its instance, and a value without that confirmation is dropped. While another device answers there, every point is unreachable and has no value; the points go on by themselves once device 1234 is back. Use it where a controller may be exchanged, or its address given to another, and a value of the wrong device would do harm. It also works for a device that refuses to say which instance it is.

## Read a watch again on request

From the next release a watch can be asked to read its points now, for example when a person opens a page or presses a refresh button: `await watch.read_again()` in Python, `watch.control().read_again()` in Rust. Every point then gets an update with a new time, even if its value is the same, and subscriptions stay as they are. Points can be named to read only those.

The reads keep to the device's turn and the client's request rate, and several requests in a row share one read. A device that is silent is probed at most every 10 seconds because of them, and its points are read when it answers. A watch that names its device's instance, while another device answers at the address, asks at the same pace whether the right one is back: request a read after you put it back, and the points start again. Use it for a request, not in a loop: an application that never stops asking polls its devices without a pause.

## When a device restarts

A controller that restarted may have lost the values commanded to it, and its subscriptions. From the next release a watch that finds a restart tells you: each point of the device gets an update with `restarted` set, in Python and in Rust, and the watch subscribes the points again by itself. `restarted` stays set in every later update. What tells you of a new restart is a `restarted.count` that differs from the last one you saw for that point:

```python
seen = {}
async for update in watch:
    point = (update.object_id, update.property_id, update.array_index)
    if update.restarted and update.restarted.count != seen.get(point):
        seen[point] = update.restarted.count
        print(update.object_id, repr(update.property_id), "restarted: check what you commanded there")
```

`restarted.at` is when the device says it restarted: a time by its own clock, or a sequence number.

A point that another watch with the same settings already holds comes with its last restart in the first update. That one may be long past, so act on it only if you commanded something there before the watch learned of it: `restarted.timestamp` in Python, `restarted.when` in Rust.

The watch goes by the device's own Time\_Of\_Device\_Restart property. It reads that when it subscribes the first point, or after its first poll if it subscribes none, after the device announced itself or sent a restart notification, and when you call `read_again()`. Its polls read it too, if the device takes ReadPropertyMultiple and says which device it is when asked. If it doesn't say that, name its instance in the watch, as shown above under [Where another device may take the address](#where-another-device-may-take-the-address), and the polls read the time all the same. An announcement alone is not taken for a restart, because any station on the network can send one.

A device whose points are all subscribed is not polled. If it restarts without announcing that, the watch does not notice, and tells you nothing. Its points are subscribed again when their subscriptions are renewed. Call `read_again()` when you have your own reason to doubt the device: the watch then finds the restart, unless it asks that device only once an hour, as the end of this section says.

Where you can't wait for such a reason, the watch can ask at an interval, but only a device whose polls read the restart time. Set `check_every` in the settings of a Rust watch, which reads the subscribed points again, or watch with `subscribe=False` in Python, which polls them. For a device that takes ReadProperty only, neither helps, because its polls don't ask for the restart time. The watch tells you of the restarts that it announces, and finds any other only when you call `read_again()`.

The same goes for a device that takes ReadPropertyMultiple but doesn't say which device it is, as long as the watch goes by its address alone. Name its instance in the watch if you know it: its polls and check reads then find the restarts that it doesn't announce too. If you watch such a device with `subscribe=False`, and your client had not heard from it before, the watch needs that instance to tell you of any restart, announced or not.

Some restarts can't be told at all, and the points wait for that renewal too. A device without that property, or whose clock doesn't move, gives no signal. A device that works out a new restart time for every answer gives four signals that are none: the watch takes the first four of those changes for restarts, and tells you nothing more until the time stays the same. And a device that corrects the time once its clock was set gives one signal too many. Two devices that share an address and an instance, which is a fault of the installation, look like one to the watch: it takes each change between them for a restart.

If a second watch with other settings, or another program, saw the restart first, ask the watch to read the device's points again. It then finds the restart too: with the values, if the device gives its restart time in the same request. A device that doesn't, such as one that takes no ReadPropertyMultiple, is asked for it separately, which can be as late as the subscription's lifetime after that. And a device that answered that question with an error, or not at all, is asked once an hour.

So is any device whose request has room for the values, but not for the restart time beside them. Its polls go on without the time. The watch tells you of its restarts up to an hour late, and of two within that hour as one. Neither an announcement nor `read_again()` makes that sooner.

## Before using COV for telemetry

Define how your application represents missing data, detects stale values, handles reconnection, and re-establishes subscriptions. Qualify the selected device and network rather than assuming every implemented service works identically on every controller.

## Sources and release scope

These instructions target **v0.16.0**. Source review is not a claim of hardware qualification.

[CLI subscription command](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/CLI.md) · [Python subscription lifecycle](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/docs/python-api.md) · [COV example](https://github.com/jscott3201/rusty-bacnet/blob/v0.16.0/examples/python/cov_subscriptions.py).

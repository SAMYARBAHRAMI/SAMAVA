package io.github.samyarbahrami.samava

/** Cover-probe prioritization/cancellation (CoverRequestQueue). */
fun coverQueueTests() {
    T.test("first request starts, duplicates join the same probe") {
        val q = CoverRequestQueue<String>()
        val first = q.request("a", "ui")
        T.expectTrue(first.startNow, "first probe starts now")
        T.expectTrue(first.waiterAccepted, "waiter recorded")
        val joined = q.request("a", "service")
        T.expectFalse(joined.startNow, "duplicate does not start a second probe")
        T.expectEq(1, q.trackedCount, "one track tracked")
        val done = q.complete("a")
        T.expectEq(listOf("ui", "service"), done.deliverTo, "both waiters delivered")
        T.expectEq(null, done.nextUri, "nothing waiting")
        T.expectEq(0, q.trackedCount, "queue empty after completion")
    }

    T.test("rapid skipping: only the latest waiting track probes") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a") // running, cannot be interrupted
        val b = q.request("b", "ui-b") // waiting
        T.expectFalse(b.startNow, "b waits behind the running probe")
        val c = q.request("c", "ui-c") // replaces b
        T.expectEq("b", c.cancelledUri, "b cancelled before opening a file")
        val d = q.request("d", "ui-d") // replaces c
        T.expectEq("c", d.cancelledUri, "c cancelled likewise")
        T.expectEq(2, q.trackedCount, "bounded: running + latest waiting")
        val doneA = q.complete("a")
        T.expectEq(emptyList<String>(), doneA.deliverTo, "stale waiters dropped, not fired")
        T.expectEq("d", doneA.nextUri, "current track probes next, not b or c")
        T.expectEq(listOf("ui-d"), doneA.nextWaiters, "d waiters carried over")
        val doneD = q.complete("d")
        T.expectEq(listOf("ui-d"), doneD.deliverTo, "current track delivered")
    }

    T.test("skipping back to the running track cancels the waiting one") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a")
        q.request("b", "ui-b")
        val back = q.request("a", "ui-a2")
        T.expectEq("b", back.cancelledUri, "b no longer current")
        T.expectFalse(back.startNow, "joins the running probe")
        val done = q.complete("a")
        T.expectEq(listOf("ui-a", "ui-a2"), done.deliverTo, "delivered as current again")
        T.expectEq(null, done.nextUri, "nothing promoted")
    }

    T.test("prioritize cached current track cancels stale waiting probe") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a")
        q.request("b", "ui-b")
        // User lands on c, whose art is cached: no request() call,
        // but b must not probe for nothing.
        T.expectEq("b", q.prioritize("c"), "waiting probe cancelled")
        val doneA = q.complete("a")
        T.expectEq(emptyList<String>(), doneA.deliverTo, "a superseded, waiters dropped")
        T.expectEq(null, doneA.nextUri, "no stale probe promoted")
        // And b can be requested afresh later (not marked art-less).
        T.expectTrue(q.request("b", "ui-b2").startNow, "b probes when current again")
    }

    T.test("prioritize running track keeps it; prioritize null drops waiters") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a")
        q.request("b", "ui-b")
        T.expectEq("b", q.prioritize("a"), "waiting cancelled, running kept")
        T.expectEq(listOf("ui-a"), q.complete("a").deliverTo, "a still delivered")

        val q2 = CoverRequestQueue<String>()
        q2.request("a", "ui-a")
        q2.request("b", "ui-b")
        T.expectEq("b", q2.prioritize(null), "no current track cancels waiting")
        T.expectEq(
            emptyList<String>(), q2.complete("a").deliverTo,
            "running result cached but waiters dropped",
        )
    }

    T.test("submitted-but-superseded probe is skipped without extracting") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a") // submitted, thread has not started it
        T.expectFalse(q.shouldSkip("a"), "current probe is not skipped")
        q.request("b", "ui-b") // user already moved on
        T.expectTrue(q.shouldSkip("a"), "superseded before extracting: skip")
        val skipped = q.finishSkipped("a")
        T.expectEq(emptyList<String>(), skipped.deliverTo, "skipped waiters dropped")
        T.expectEq("b", skipped.nextUri, "current track promoted")
        T.expectFalse(q.shouldSkip("b"), "promoted probe runs")
        T.expectEq(listOf("ui-b"), q.complete("b").deliverTo, "b delivered")
        // A skipped track is not poisoned: asking again probes it.
        T.expectTrue(q.request("a", "ui-a2").startNow, "a probes when asked again")
    }

    T.test("waiters are capped under refresh spam") {
        val q = CoverRequestQueue<String>()
        q.request("a", "w0")
        // Service re-asks on every state refresh while a slow probe
        // runs; the list must not grow without bound.
        var accepted = 1
        repeat(100) { i -> if (q.request("a", "w${i + 1}").waiterAccepted) accepted++ }
        T.expectEq(CoverRequestQueue.MAX_WAITERS, accepted, "waiter cap holds")
        T.expectEq(
            CoverRequestQueue.MAX_WAITERS, q.complete("a").deliverTo.size,
            "only capped waiters delivered",
        )
        // Same cap on the waiting slot.
        val q2 = CoverRequestQueue<String>()
        q2.request("a", "ui-a")
        var pendingAccepted = 0
        repeat(100) { if (q2.request("b", "w$it").waiterAccepted) pendingAccepted++ }
        T.expectEq(CoverRequestQueue.MAX_WAITERS, pendingAccepted, "pending cap holds")
    }

    T.test("thousand-skip burst stays bounded and lands on the last track") {
        val q = CoverRequestQueue<String>()
        q.request("track-0", "ui")
        for (i in 1..1000) {
            q.request("track-$i", "ui")
            T.expectTrue(q.trackedCount <= 2, "tracked bounded at skip $i")
        }
        val done = q.complete("track-0")
        T.expectEq("track-1000", done.nextUri, "only the final track probes next")
        T.expectEq(listOf("ui"), q.complete("track-1000").deliverTo, "final delivered")
        T.expectEq(0, q.trackedCount, "nothing leaked after the burst")
    }

    T.test("failed executor hand-off completes and promotes (pass 19)") {
        // CoverArt.submitProbe: if executor.execute itself throws,
        // it completes the running slot (waiters get null art) and
        // submits the promoted waiting track. The queue contract
        // that keeps art from wedging for the process lifetime:
        // completion delivers the current waiters, promotes the
        // waiting track, and a later re-request starts afresh.
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a") // hand-off fails for a
        q.request("b", "ui-b") // waiting behind a
        val failed = q.complete("a")
        T.expectEq(emptyList<String>(), failed.deliverTo, "a superseded: waiters dropped")
        T.expectEq("b", failed.nextUri, "b promoted after the failure")
        T.expectEq(listOf("ui-b"), failed.nextWaiters, "b waiters carried")
        T.expectEq(listOf("ui-b"), q.complete("b").deliverTo, "b delivered")
        T.expectEq(0, q.trackedCount, "nothing wedged")
        T.expectTrue(q.request("a", "ui-a2").startNow, "a probes when asked again")
        // Failure with nobody waiting: current waiters are
        // delivered (null art) and the slot frees immediately.
        val q2 = CoverRequestQueue<String>()
        q2.request("x", "ui-x")
        T.expectEq(listOf("ui-x"), q2.complete("x").deliverTo, "x waiters delivered")
        T.expectTrue(q2.request("y", "ui-y").startNow, "next probe starts")
    }

    T.test("completing an unknown or already-finished track is a no-op") {
        val q = CoverRequestQueue<String>()
        q.request("a", "ui-a")
        T.expectEq(null, q.complete("zzz").nextUri, "unknown completion ignored")
        T.expectEq(1, q.trackedCount, "running probe untouched")
        q.complete("a")
        T.expectEq(emptyList<String>(), q.complete("a").deliverTo, "double completion ignored")
        T.expectEq(0, q.trackedCount, "still empty")
    }
}

/*
 * Smoke test for the C ABI of libtomospeak_core.a, compiled against the real
 * include/tomospeak.h. It validates struct layout, symbol availability and
 * the error paths which work without a server. Build & run with
 * tests/cabi/run.sh (see README.md).
 */
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <tomospeak.h>

static int event_count = 0;
static TsEventKind last_kind = TsEvent_Connected;
static char last_text[256] = "";

static void counting_cb(const TsEvent* event, void* userdata)
{
    (void)userdata;
    event_count++;
    last_kind = event->kind;
    if (event->text) {
        strncpy(last_text, event->text, sizeof(last_text) - 1);
    }
}

int main(void)
{
    /* Layout checks: these static asserts run at compile time. */
    static_assert(sizeof(TsChannel) == 40, "TsChannel layout changed");
    static_assert(sizeof(TsUser) == 32, "TsUser layout changed");
    static_assert(sizeof(TsEvent) == 64, "TsEvent layout changed");
    static_assert(sizeof(TsEventKind) == sizeof(int), "TsEventKind must be an int");

    /* Lifecycle */
    TsCore* core = ts_core_create(counting_cb, NULL);
    assert(core != NULL);
    assert(ts_is_connected(core) == false);
    assert(ts_last_error(core) == NULL);

    /* Commands without a connection must fail cleanly, without crashing. */
    assert(ts_set_nickname(core, "someone") != 0);
    assert(ts_last_error(core) != NULL);
    printf("set_nickname error: %s\n", ts_last_error(core));

    assert(ts_poke(core, 1) != 0);
    assert(ts_send_channel_message(core, "hi") != 0);
    assert(ts_set_user_volume(core, 1, -3.0f) != 0); /* not implemented yet */
    printf("set_user_volume error: %s\n", ts_last_error(core));

    /* NULL handling must not crash. */
    ts_disconnect(NULL);
    ts_core_destroy(NULL);
    assert(ts_set_nickname(NULL, "x") != 0);

    /* An empty address is rejected synchronously. */
    assert(ts_connect(core, "", "nick", NULL) != 0);
    assert(ts_last_error(core) != NULL);
    assert(event_count == 0); /* no callback happened so far */

    /* Destroy while (never) connected. */
    ts_core_destroy(core);
    printf("cabi smoke test OK\n");
    return 0;
}

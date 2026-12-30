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
    assert(ts_self_id(core) == 0);

    /* Commands without a connection must fail cleanly, without crashing. */
    assert(ts_set_nickname(core, "someone") != 0);
    assert(ts_last_error(core) != NULL);
    printf("set_nickname error: %s\n", ts_last_error(core));

    assert(ts_poke(core, 1) != 0);
    assert(ts_send_channel_message(core, "hi") != 0);

    /* Per-user volume / mute are purely local: valid even when disconnected
     * and always return 0 for a valid core. */
    assert(ts_set_user_volume(core, 1, -3.0f) == 0);
    assert(ts_set_user_volume(core, 1, 999.0f) == 0);   /* clamped */
    assert(ts_mute_user(core, 1, true) == 0);
    assert(ts_mute_user(core, 1, false) == 0);

    /* Own mute toggles only update local flags while disconnected. */
    ts_set_input_mute(core, true);
    ts_set_input_mute(core, false);
    ts_set_output_mute(core, true);
    ts_set_output_mute(core, false);
    ts_set_away(core, true);
    ts_set_away(core, false);

    /* Audio device lists are always a valid string (possibly empty). */
    const char* inputs = ts_audio_input_devices(core);
    const char* outputs = ts_audio_output_devices(core);
    assert(inputs != NULL);
    assert(outputs != NULL);
    printf("input devices: %s\n", *inputs ? inputs : "<none>");
    printf("output devices: %s\n", *outputs ? outputs : "<none>");

    /* Unknown device names are rejected synchronously with an error message. */
    assert(ts_set_audio_input_device(core, "no-such-input-device-xyz") != 0);
    assert(ts_last_error(core) != NULL);
    printf("set_audio_input_device error: %s\n", ts_last_error(core));
    assert(ts_set_audio_output_device(core, "no-such-output-device-xyz") != 0);

    /* Gate / PTT setters are NULL-safe and always accepted. */
    ts_set_gate_threshold_db(core, -50.0f);
    ts_set_gate_threshold_db(core, 999.0f);   /* clamped */
    ts_set_ptt_enabled(core, true);
    ts_set_ptt_pressed(core, true);
    ts_set_ptt_enabled(core, false);

    /* NULL handling must not crash. */
    ts_disconnect(NULL);
    ts_core_destroy(NULL);
    assert(ts_set_nickname(NULL, "x") != 0);
    ts_set_input_mute(NULL, true);
    ts_set_output_mute(NULL, true);
    ts_set_gate_threshold_db(NULL, -30.0f);
    ts_set_ptt_enabled(NULL, true);
    ts_set_ptt_pressed(NULL, true);
    assert(ts_audio_input_devices(NULL) == NULL);
    assert(ts_audio_output_devices(NULL) == NULL);
    assert(ts_set_audio_input_device(NULL, NULL) != 0);
    assert(ts_set_audio_output_device(NULL, NULL) != 0);
    assert(ts_self_id(NULL) == 0);
    assert(ts_last_error(NULL) == NULL);

    /* An empty address is rejected synchronously. */
    assert(ts_connect(core, "", "nick", NULL) != 0);
    assert(ts_last_error(core) != NULL);
    assert(event_count == 0); /* no callback happened so far */

    /* Destroy while (never) connected. */
    ts_core_destroy(core);
    printf("cabi smoke test OK\n");
    return 0;
}

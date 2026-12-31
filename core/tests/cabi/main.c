/*
 * Smoke test for the C ABI of libtomospeak_core.a, compiled against the real
 * include/tomospeak.h. It validates struct layout, symbol availability and
 * the error paths which work without a server. Build & run with
 * tests/cabi/run.sh (see README.md).
 */
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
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
    static_assert(offsetof(TsUser, whispering) == 28, "TsUser.whispering offset changed");
    static_assert(sizeof(TsEvent) == 64, "TsEvent layout changed");
    static_assert(sizeof(TsEventKind) == sizeof(int), "TsEventKind must be an int");

    /* Keep the default identity store inside a temp directory so the test
     * never touches the user's real config. */
    char tmp_template[] = "/tmp/tomospeak-cabi-XXXXXX";
    char* tmp_dir = mkdtemp(tmp_template);
    assert(tmp_dir != NULL);
    setenv("XDG_CONFIG_HOME", tmp_dir, 1);

    /* Lifecycle */
    TsCore* core = ts_core_create(counting_cb, NULL);
    assert(core != NULL);
    assert(ts_is_connected(core) == false);
    assert(ts_last_error(core) == NULL);
    assert(ts_self_id(core) == 0);

    /* Identity store: temp dir, default identity, create/select/delete. */
    assert(ts_identity_set_dir(core, tmp_dir) == 0);
    const char* ids = ts_identities(core);
    assert(ids != NULL);
    assert(ids[0] != '\0');
    assert(strstr(ids, "default") != NULL);
    const char* active = ts_identity_active(core);
    assert(active != NULL && strcmp(active, "default") == 0);
    const char* uid_default = ts_identity_uid(core, "default");
    assert(uid_default != NULL && uid_default[0] != '\0');
    printf("default identity uid: %s\n", uid_default);
    const char* uid_none = ts_identity_uid(core, "no-such-identity");
    assert(uid_none != NULL && uid_none[0] == '\0');
    const char* uid_null = ts_identity_uid(core, NULL);
    assert(uid_null != NULL && uid_null[0] == '\0');

    assert(ts_identity_create(core, "") != 0);
    assert(ts_last_error(core) != NULL);
    assert(ts_identity_create(core, NULL) != 0);
    assert(ts_identity_create(core, "alice") == 0);
    assert(strcmp(ts_identity_active(core), "alice") == 0);
    ids = ts_identities(core);
    assert(ids != NULL && strstr(ids, "default") != NULL && strstr(ids, "alice") != NULL);
    assert(ts_identity_create(core, "alice") != 0);
    assert(ts_last_error(core) != NULL);

    assert(ts_identity_select(core, "no-such-identity") != 0);
    assert(ts_last_error(core) != NULL);
    assert(ts_identity_select(core, "default") == 0);
    assert(strcmp(ts_identity_active(core), "default") == 0);
    assert(ts_identity_delete(core, "no-such-identity") != 0);
    assert(ts_identity_delete(core, "alice") == 0);
    ids = ts_identities(core);
    assert(ids != NULL && strstr(ids, "alice") == NULL);
    assert(ts_identity_delete(core, "default") != 0); /* last remaining */
    assert(ts_identity_delete(core, NULL) != 0);
    assert(ts_last_error(core) != NULL);

    /* NULL dir restores the default dir (inside XDG_CONFIG_HOME = tmp_dir). */
    assert(ts_identity_set_dir(core, NULL) == 0);
    ids = ts_identities(core);
    assert(ids != NULL && strstr(ids, "default") != NULL);
    assert(ts_identity_set_dir(core, tmp_dir) == 0);

    /* Group caches are valid (empty) strings while disconnected. */
    const char* sg = ts_server_groups(core);
    const char* cg = ts_channel_groups(core);
    const char* usg = ts_user_server_groups(core, 1);
    const char* ucg = ts_user_channel_group(core, 1);
    assert(sg != NULL && cg != NULL && usg != NULL && ucg != NULL);
    assert(sg[0] == '\0' && cg[0] == '\0' && usg[0] == '\0' && ucg[0] == '\0');
    printf("server groups: %s\n", *sg ? sg : "<none>");
    printf("channel groups: %s\n", *cg ? cg : "<none>");

    /* Commands without a connection must fail cleanly, without crashing. */
    assert(ts_set_nickname(core, "someone") != 0);
    assert(ts_last_error(core) != NULL);
    printf("set_nickname error: %s\n", ts_last_error(core));

    assert(ts_poke(core, 1) != 0);
    assert(ts_send_channel_message(core, "hi") != 0);

    /* M3 commands without a connection fail cleanly. */
    assert(ts_set_user_server_group(core, 1, 8, true) != 0);
    assert(ts_last_error(core) != NULL);
    assert(ts_set_user_server_group(core, 1, 8, false) != 0);
    assert(ts_set_user_channel_group(core, 1, 8) != 0);
    assert(ts_request_user_permissions(core, 1) != 0);
    assert(ts_last_error(core) != NULL);
    assert(ts_edit_channel(core, 1, "x", "y", "z") != 0);
    assert(ts_enter_channel(core, 1, NULL) != 0);
    assert(ts_enter_channel(core, 1, "pw") != 0);
    assert(ts_set_client_description(core, 0, "hi") != 0);
    assert(ts_set_client_description(core, 5, "hi") != 0);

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

    /* M4 DSP setters: NULL-safe and work offline regardless of connection. */
    ts_set_noise_reduction(core, true);
    ts_set_noise_reduction(core, false);
    ts_set_transient_suppression(core, true);
    ts_set_transient_suppression(core, false);
    ts_set_echo_cancellation(core, false);
    ts_set_echo_cancellation(core, true);
    ts_set_playback_duck_db(core, 12.0f);
    ts_set_playback_duck_db(core, 999.0f);   /* clamped */
    ts_set_playback_duck_db(core, 0.0f);

    /* M5 whisper targets: validation happens synchronously; valid lists are
     * accepted even while disconnected (stored for the next transmission). */
    {
        uint64_t clients[] = {1, 2, 2};
        uint64_t channels[] = {2, 3};
        uint64_t too_many[260];
        for (size_t i = 0; i < 260; i++) {
            too_many[i] = i + 1;
        }
        assert(ts_set_whisper_targets(core, clients, 3, channels, 2) == 0);
        assert(ts_set_whisper_targets(core, clients, 1, NULL, 0) == 0);
        assert(ts_set_whisper_targets(core, NULL, 0, channels, 1) == 0);
        assert(ts_set_whisper_targets(core, NULL, 0, NULL, 0) == 0); /* clear */
        assert(ts_set_whisper_targets(core, NULL, 1, NULL, 0) != 0);
        assert(ts_last_error(core) != NULL);
        assert(ts_set_whisper_targets(core, NULL, 0, NULL, 1) != 0);
        assert(ts_set_whisper_targets(core, too_many, 256, NULL, 0) != 0);
        assert(ts_set_whisper_targets(core, NULL, 0, too_many, 256) != 0);
        assert(ts_last_error(core) != NULL);
        uint64_t bad_client[] = {0};
        uint64_t bad_client_big[] = {70000};
        uint64_t bad_channel[] = {0};
        assert(ts_set_whisper_targets(core, bad_client, 1, NULL, 0) != 0);
        assert(ts_set_whisper_targets(core, bad_client_big, 1, NULL, 0) != 0);
        assert(ts_set_whisper_targets(core, NULL, 0, bad_channel, 1) != 0);
        assert(ts_last_error(core) != NULL);
        assert(ts_set_whisper_targets(core, NULL, 0, NULL, 0) == 0);
    }

    /* M4 notifications: write a tiny handcrafted 16-bit PCM mono 8 kHz WAV
     * ("ping.wav") into the temp folder, point the engine at it and trigger
     * valid, missing and rejected events. None of these may crash or block. */
    {
        unsigned char wav[] = {
            'R','I','F','F', 52,0,0,0, 'W','A','V','E',
            'f','m','t',' ', 16,0,0,0,
            1,0,             /* PCM */
            1,0,             /* mono */
            0x40,0x1F,0,0,   /* 8000 Hz */
            0x80,0x3E,0,0,   /* byte rate 16000 */
            2,0,             /* block align */
            16,0,            /* bits per sample */
            'd','a','t','a', 16,0,0,0,
            0,0, 0,0x10, 0,0, 0xF0,0xFF, 0,0, 0,0x20, 0,0, 0,0x10
        };
        char wav_path[512];
        snprintf(wav_path, sizeof(wav_path), "%s/ping.wav", tmp_dir);
        FILE* f = fopen(wav_path, "wb");
        assert(f != NULL);
        assert(fwrite(wav, 1, sizeof(wav), f) == sizeof(wav));
        fclose(f);

        assert(ts_set_notification_dir(core, tmp_dir) == 0);
        ts_set_notification_volume(core, 0.5f);
        ts_play_notification(core, "ping");
        ts_set_notification_volume(core, 0.0f);
        ts_play_notification(core, "ping");
        ts_set_notification_volume(core, 999.0f); /* clamped */
        ts_play_notification(core, "no_such_sound_xyz"); /* missing: silent */
        ts_play_notification(core, "../ping");           /* rejected stem */
        ts_play_notification(core, NULL);
        assert(ts_set_notification_dir(core, "") == 0);   /* empty disables */
        ts_play_notification(core, "ping");
        assert(ts_set_notification_dir(core, NULL) == 0); /* NULL disables */
        ts_play_notification(core, "ping");
    }

    /* NULL handling must not crash. */
    ts_disconnect(NULL);
    ts_core_destroy(NULL);
    assert(ts_set_nickname(NULL, "x") != 0);
    ts_set_input_mute(NULL, true);
    ts_set_output_mute(NULL, true);
    ts_set_gate_threshold_db(NULL, -30.0f);
    ts_set_ptt_enabled(NULL, true);
    ts_set_ptt_pressed(NULL, true);
    ts_set_noise_reduction(NULL, true);
    ts_set_transient_suppression(NULL, true);
    ts_set_echo_cancellation(NULL, true);
    ts_set_playback_duck_db(NULL, 10.0f);
    assert(ts_set_whisper_targets(NULL, NULL, 0, NULL, 0) != 0);
    assert(ts_set_whisper_targets(NULL, NULL, 1, NULL, 0) != 0);
    assert(ts_set_notification_dir(NULL, tmp_dir) != 0);
    assert(ts_set_notification_dir(NULL, NULL) != 0);
    ts_play_notification(NULL, "ping");
    ts_play_notification(NULL, NULL);
    ts_set_notification_volume(NULL, 0.5f);
    assert(ts_audio_input_devices(NULL) == NULL);
    assert(ts_audio_output_devices(NULL) == NULL);
    assert(ts_set_audio_input_device(NULL, NULL) != 0);
    assert(ts_set_audio_output_device(NULL, NULL) != 0);
    assert(ts_set_client_description(NULL, 0, "x") != 0);
    assert(ts_enter_channel(NULL, 1, NULL) != 0);
    assert(ts_edit_channel(NULL, 1, NULL, NULL, NULL) != 0);
    assert(ts_server_groups(NULL) == NULL);
    assert(ts_channel_groups(NULL) == NULL);
    assert(ts_user_server_groups(NULL, 1) == NULL);
    assert(ts_user_channel_group(NULL, 1) == NULL);
    assert(ts_set_user_server_group(NULL, 1, 8, true) != 0);
    assert(ts_set_user_channel_group(NULL, 1, 8) != 0);
    assert(ts_request_user_permissions(NULL, 1) != 0);
    assert(ts_identity_set_dir(NULL, NULL) != 0);
    assert(ts_identity_set_dir(NULL, tmp_dir) != 0);
    assert(ts_identities(NULL) == NULL);
    assert(ts_identity_active(NULL) == NULL);
    assert(ts_identity_uid(NULL, "default") == NULL);
    assert(ts_identity_uid(NULL, NULL) == NULL);
    assert(ts_identity_select(NULL, "default") != 0);
    assert(ts_identity_create(NULL, "x") != 0);
    assert(ts_identity_delete(NULL, "default") != 0);
    assert(ts_self_id(NULL) == 0);
    assert(ts_last_error(NULL) == NULL);

    /* An empty address is rejected synchronously. */
    assert(ts_connect(core, "", "nick", NULL) != 0);
    assert(ts_last_error(core) != NULL);
    assert(event_count == 0); /* no callback happened so far */

    /* Destroy while (never) connected. */
    ts_core_destroy(core);
    char rm_cmd[512];
    snprintf(rm_cmd, sizeof(rm_cmd), "rm -rf '%s'", tmp_dir);
    if (system(rm_cmd) != 0) {
        fprintf(stderr, "warning: could not remove %s\n", tmp_dir);
    }
    printf("cabi smoke test OK\n");
    return 0;
}

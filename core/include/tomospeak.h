/*
 * tomospeak - C ABI contract between the Rust feature layer (core/) and the
 * Qt Widgets UI layer (src/).
 *
 * Rules:
 *  - All strings are UTF-8, NUL-terminated, owned by the core unless stated
 *    otherwise. Pointers in event structs are only valid for the duration of
 *    the callback invocation.
 *  - Events are delivered on the core's own thread; the UI side must queue
 *    them and marshal to the GUI thread before touching any widget.
 *  - Commands are thread-safe: they may be called from any thread.
 *  - Functions returning int return 0 on success, non-zero on failure; call
 *    ts_last_error() for a human-readable description.
 */
#ifndef TOMOSPEAK_H
#define TOMOSPEAK_H

#include <stdint.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct TsCore TsCore;

typedef enum {
    TsEvent_Connected = 0,       /* text = server name                    */
    TsEvent_ConnectFailed,       /* text = error description              */
    TsEvent_Disconnected,        /* text = reason (may be NULL)           */
    TsEvent_ServerUpdated,       /* text = server name                    */
    TsEvent_ChannelListUpdated,  /* channels = full list                  */
    TsEvent_UserListUpdated,     /* users = all visible users             */
    TsEvent_UserUpdated,         /* users = 1 entry, target_id = user id  */
    TsEvent_UserLeft,            /* target_id = user id                   */
    TsEvent_MessageReceived,     /* text = message, target_id = sender id */
    TsEvent_PokeReceived,        /* text = poke message                   */
    TsEvent_MicLevel,            /* level = current input level (0..1)    */
    TsEvent_Error,               /* text = error description              */
    TsEvent_UserGroups,          /* text = '\n'-separated "id\tname" lines of
                                  * the user's server groups;
                                  * target_id = user id                   */
    TsEvent_UserPermissions,     /* text = '\n'-separated permission rows;
                                  * target_id = user id                   */
} TsEventKind;

typedef struct TsChannel {
    uint64_t id;
    uint64_t parent_id;      /* 0 = root level                    */
    int32_t  order;          /* sibling sort order                */
    uint32_t user_count;
    bool     has_password;
    const char* name;        /* UTF-8, valid during callback only */
} TsChannel;

typedef struct TsUser {
    uint64_t id;
    uint64_t channel_id;
    const char* nickname;    /* UTF-8, valid during callback only */
    bool input_muted;        /* their mic                         */
    bool output_muted;       /* their speakers                    */
    bool away;
    bool talking;            /* speaking right now                */
    bool whispering;         /* speaking via whisper right now    */
} TsUser;

typedef struct TsEvent {
    TsEventKind    kind;
    const char*    text;         /* may be NULL                    */
    uint64_t       target_id;    /* user or channel id, may be 0   */
    float          level;        /* TsEvent_MicLevel only          */
    const TsChannel* channels;   /* array, valid during callback   */
    uint32_t         channel_count;
    const TsUser*    users;       /* array, valid during callback   */
    uint32_t         user_count;
} TsEvent;

/* Called by the core whenever something happens. Re-entrancy is not
 * allowed: do not call back into the core from inside the callback. */
typedef void (*TsEventCallback)(const TsEvent* event, void* userdata);

/* Lifecycle -------------------------------------------------------------*/
TsCore* ts_core_create(TsEventCallback cb, void* userdata);
void    ts_core_destroy(TsCore*);

/* Connection ------------------------------------------------------------*/
/* address: "host[:port]"; password may be NULL. Returns 0 once the
 * connection attempt was started (not necessarily established). */
int  ts_connect(TsCore* core, const char* address, const char* nickname,
                const char* password);
void ts_disconnect(TsCore* core);
bool ts_is_connected(TsCore* core);

/* Own client ------------------------------------------------------------*/
void ts_set_input_mute(TsCore* core, bool muted);
void ts_set_output_mute(TsCore* core, bool muted);
void ts_set_away(TsCore* core, bool away);
int  ts_set_nickname(TsCore* core, const char* nickname);
/* Set the client description ("about" text). client_id 0 means our own
 * client; a non-zero id targets another client (server may deny). */
int  ts_set_client_description(TsCore* core, uint64_t client_id,
                               const char* description);

/* Channels --------------------------------------------------------------*/
/* Move into a channel. password: NULL or empty when the channel has none.
 * Returns 0 once the move was requested; failures arrive asynchronously as
 * TsEvent_Error. */
int ts_enter_channel(TsCore* core, uint64_t channel_id, const char* password);
int ts_create_channel(TsCore* core, const char* name, uint64_t parent_id);
/* Edit a channel. name/topic/password: NULL = leave unchanged; an empty
 * password clears the channel password. */
int ts_edit_channel(TsCore* core, uint64_t channel_id, const char* name,
                    const char* topic, const char* password);
int ts_delete_channel(TsCore* core, uint64_t channel_id);

/* Interaction with other users ------------------------------------------*/
/* NOTE: 频道/服务器文字聊天已弃用；私聊保留（待实现）。
 * ts_send_channel_message 仅作为占位保留，UI 不得调用。 */
int ts_send_channel_message(TsCore* core, const char* text);
int ts_send_private_message(TsCore* core, uint64_t client_id, const char* text);
int ts_poke(TsCore* core, uint64_t client_id);
/* Local (client-side only) volume adjustment for one user, in dB. */
int ts_set_user_volume(TsCore* core, uint64_t client_id, float db);
int ts_mute_user(TsCore* core, uint64_t client_id, bool muted);
int ts_kick_user(TsCore* core, uint64_t client_id, const char* reason);
int ts_ban_user(TsCore* core, uint64_t client_id, const char* reason);

/* Audio (M2) -------------------------------------------------------------*/
/* Device lists: '\n'-separated display names, valid until the next call on
 * the same core. Empty string when no device is available. The first entry
 * is the system default device. */
const char* ts_audio_input_devices(TsCore* core);
const char* ts_audio_output_devices(TsCore* core);
/* Select a device by display name (NULL/empty = system default).
 * Returns 0 if accepted, non-zero + ts_last_error() if the device is unknown. */
int ts_set_audio_input_device(TsCore* core, const char* name);
int ts_set_audio_output_device(TsCore* core, const char* name);
/* Volume gate: threshold in dBFS, clamped to -50..+50. Input is transmitted
 * only while its level is >= threshold, not muted, and (if PTT is enabled)
 * PTT is pressed. TsEvent_MicLevel reports input level 0..1 (mapped -50..0 dB)
 * in real time regardless of connection state. */
void ts_set_gate_threshold_db(TsCore* core, float db);
/* Push-to-talk: while enabled transmit only while pressed. */
void ts_set_ptt_enabled(TsCore* core, bool enabled);
void ts_set_ptt_pressed(TsCore* core, bool pressed);

/* Groups & permissions (M3) ----------------------------------------------*/
/* Server/channel group list as '\n'-separated "id\tname" lines, valid until
 * the next call on the same core. Empty while unknown (fetched automatically
 * after connecting; needs the corresponding server permission). */
const char* ts_server_groups(TsCore* core);
const char* ts_channel_groups(TsCore* core);
/* The server groups of one user ("id\tname" lines) and the user's channel
 * group ("id\tname" or empty), cached from the server's client view. */
const char* ts_user_server_groups(TsCore* core, uint64_t client_id);
const char* ts_user_channel_group(TsCore* core, uint64_t client_id);
/* Add/remove a server group from a user, or set the user's channel group
 * (for the channel the user is currently in). The core resolves the client
 * database id itself. */
int ts_set_user_server_group(TsCore* core, uint64_t client_id,
                             uint64_t group_id, bool add);
int ts_set_user_channel_group(TsCore* core, uint64_t client_id,
                              uint64_t group_id);
/* Ask the server for a user's explicit permissions. The answer arrives
 * asynchronously as TsEvent_UserPermissions (target_id = client id,
 * text = '\n'-separated "name = value" rows). */
int ts_request_user_permissions(TsCore* core, uint64_t client_id);

/* Identities (M3) ---------------------------------------------------------*/
/* Identities are stored in "<dir>/identities.json" (mode 0600); the default
 * dir is $XDG_CONFIG_HOME/tomospeak or ~/.config/tomospeak. The active
 * identity is used for every ts_connect and updated on the server's request
 * (identity level). NULL-safe: all functions tolerate a NULL core. */
/* Override the storage dir before the first connect. NULL restores the
 * default. Returns 0 on success. */
int ts_identity_set_dir(TsCore* core, const char* dir);
/* '\n'-separated identity names, valid until the next call on the same
 * core. Never empty: a fresh store starts with one identity "default". */
const char* ts_identities(TsCore* core);
/* Name of the active identity ("" when unknown). */
const char* ts_identity_active(TsCore* core);
/* TeamSpeak unique id (base64 public key) of an identity, for display.
 * Valid until the next identity call. Empty when the name is unknown. */
const char* ts_identity_uid(TsCore* core, const char* name);
/* Switch the active identity (takes effect on the next connect). */
int ts_identity_select(TsCore* core, const char* name);
/* Generate and persist a new identity, selecting it. Empty name is an
 * error; an existing name is rejected. */
int ts_identity_create(TsCore* core, const char* name);
/* Delete an identity by name. The last remaining identity cannot be
 * deleted. */
int ts_identity_delete(TsCore* core, const char* name);

/* DSP (M4) ---------------------------------------------------------------*/
/* Capture-side processing and playback ducking. All setters are NULL-safe
 * and work regardless of connection state (the audio engine exists from
 * core creation). Defaults: noise reduction / transient suppression on,
 * echo cancellation off (experimental), ducking off. */
void ts_set_noise_reduction(TsCore* core, bool enabled);
void ts_set_transient_suppression(TsCore* core, bool enabled);
/* Experimental single-channel echo canceller; enable only when using
 * speakers (with headphones the mic cannot pick up playback). */
void ts_set_echo_cancellation(TsCore* core, bool enabled);
/* Attenuate incoming playback by this many dB while we transmit
 * (0 = off, clamped to 0..40). */
void ts_set_playback_duck_db(TsCore* core, float db);

/* Whisper / targeted voice (M5) ------------------------------------------*/
/* Restrict outgoing voice to the given clients and the members of the given
 * channels. Lists are copied; the caller may free them after return. Passing
 * NULL/0 for both clears whisper mode (normal channel voice). Each count is
 * limited to 255; client ids must be non-zero and fit in 16 bits. Returns 0 on success,
 * non-zero + ts_last_error() on invalid input. Targets are cleared
 * automatically when the connection ends. NULL core is safe (returns -1). */
int ts_set_whisper_targets(TsCore* core,
                           const uint64_t* client_ids, uint32_t client_count,
                           const uint64_t* channel_ids, uint32_t channel_count);

/* Notification sounds (M4) -----------------------------------------------*/
/* Play short notification sounds (TeamSpeak soundpack .wav files).
 * dir: soundpack folder containing "<event>.wav" files (e.g. the TeamSpeak
 * client's sound/default). NULL/empty disables sounds. The core decodes
 * 16-bit PCM wavs (mono/stereo, any common rate) and mixes them into the
 * playback stream; a missing file or dir is silently ignored. */
int ts_set_notification_dir(TsCore* core, const char* dir);
/* Play "<dir>/<event>.wav" once (event without extension). Errors are
 * silent by design: notifications must never disturb the client. */
void ts_play_notification(TsCore* core, const char* event);
/* Scale notification playback volume: 0.0 = silent, 1.0 = full (default),
 * clamped to 0..1; NaN is ignored. */
void ts_set_notification_volume(TsCore* core, float volume);

/* Queries ---------------------------------------------------------------*/
/* Own client id (0 while unknown / not connected). */
uint64_t    ts_self_id(TsCore* core);
const char* ts_last_error(TsCore* core);

#ifdef __cplusplus
}
#endif
#endif /* TOMOSPEAK_H */

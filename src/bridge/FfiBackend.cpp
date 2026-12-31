#ifdef TOMOSPEAK_WITH_CORE
#include "FfiBackend.h"
#include <QMetaObject>
#include <QStandardPaths>
#include <vector>

namespace {
QString safeText(const char* s) {
    return s ? QString::fromUtf8(s) : QString();
}

/* C ABI 的组列表格式："id\tname" 行，'\n' 分隔 */
QList<TsGroupInfo> parseGroups(const char* s) {
    QList<TsGroupInfo> out;
    if (!s)
        return out;
    const QStringList lines = QString::fromUtf8(s).split(QLatin1Char('\n'), Qt::SkipEmptyParts);
    for (const QString& line : lines) {
        const int tab = line.indexOf(QLatin1Char('\t'));
        TsGroupInfo g;
        g.id = (tab >= 0 ? line.left(tab) : line).toULongLong();
        g.name = tab >= 0 ? line.mid(tab + 1) : line;
        out << g;
    }
    return out;
}
} // namespace

FfiBackend::FfiBackend(QObject* parent) : TsBackend(parent) {
    m_core = ts_core_create(&FfiBackend::onEvent, this);
    if (!m_core) {
        qWarning("FfiBackend: ts_core_create failed");
        emit errorOccurred(QStringLiteral("Rust core 初始化失败"));
        return;
    }
    /* 身份与 QSettings 同目录（~/.config/tomospeak），与 UI 配置一致 */
    const QString cfgDir = QStandardPaths::writableLocation(QStandardPaths::AppConfigLocation);
    if (!cfgDir.isEmpty()) {
        const QByteArray dir = cfgDir.toUtf8();
        ts_identity_set_dir(m_core, dir.constData());
    }
    auto splitDevices = [](const char* s) {
        QStringList out;
        if (!s)
            return out;
        for (const QString& name : QString::fromUtf8(s).split(QLatin1Char('\n'), Qt::SkipEmptyParts))
            out << name;
        return out;
    };
    const QStringList ins = splitDevices(ts_audio_input_devices(m_core));
    const QStringList outs = splitDevices(ts_audio_output_devices(m_core));
    m_inputDevices = ins.isEmpty() ? QStringList{QStringLiteral("default")} : ins;
    m_outputDevices = outs.isEmpty() ? QStringList{QStringLiteral("default")} : outs;
}

FfiBackend::~FfiBackend() {
    if (m_core)
        ts_core_destroy(m_core);
}

/* ---- Rust 线程回调：深拷贝后入队，调度到 GUI 线程 ---- */

void FfiBackend::onEvent(const TsEvent* e, void* userdata) {
    if (!e)
        return;
    auto* self = static_cast<FfiBackend*>(userdata);
    Pending p;
    p.kind = e->kind;
    p.text = safeText(e->text);
    p.targetId = e->target_id;
    p.level = e->level;
    for (uint32_t i = 0; i < e->channel_count; ++i) {
        const TsChannel& c = e->channels[i];
        TsChannelInfo ci;
        ci.id = c.id;
        ci.parentId = c.parent_id;
        ci.order = c.order;
        ci.userCount = c.user_count;
        ci.hasPassword = c.has_password;
        ci.name = safeText(c.name);
        p.channels << ci;
    }
    for (uint32_t i = 0; i < e->user_count; ++i) {
        const TsUser& u = e->users[i];
        TsUserInfo ui;
        ui.id = u.id;
        ui.channelId = u.channel_id;
        ui.nickname = safeText(u.nickname);
        ui.inputMuted = u.input_muted;
        ui.outputMuted = u.output_muted;
        ui.away = u.away;
        ui.talking = u.talking;
        ui.whispering = u.whispering;
        p.users << ui;
    }
    {
        QMutexLocker lk(&self->m_mutex);
        self->m_queue.enqueue(p);
    }
    QMetaObject::invokeMethod(self, [self] { self->drain(); }, Qt::QueuedConnection);
}

void FfiBackend::drain() {
    for (;;) {
        Pending p;
        {
            QMutexLocker lk(&m_mutex);
            if (m_queue.isEmpty())
                return;
            p = m_queue.dequeue();
        }
        switch (p.kind) {
        case TsEvent_Connected:
            m_connected = true;
            m_serverName = p.text;
            if (m_core)
                m_selfId = ts_self_id(m_core);
            emit connected(p.text.isEmpty() ? QStringLiteral("服务器") : p.text);
            break;
        case TsEvent_ConnectFailed:
            m_connected = false;
            emit connectFailed(p.text);
            break;
        case TsEvent_Disconnected:
            m_connected = false;
            m_channels.clear();
            m_users.clear();
            m_currentChannel = 0;
            m_selfId = 0;
            emit channelListUpdated();
            emit userListUpdated();
            emit disconnected(p.text);
            break;
        case TsEvent_ServerUpdated:
            m_serverName = p.text;
            emit serverUpdated(p.text);
            break;
        case TsEvent_ChannelListUpdated:
            if (!p.channels.isEmpty())
                m_channels = p.channels;
            emit channelListUpdated();
            break;
        case TsEvent_UserListUpdated:
            if (!p.users.isEmpty())
                m_users = p.users;
            syncSelf();
            emit userListUpdated();
            break;
        case TsEvent_UserUpdated:
            if (p.users.isEmpty())
                break;
            for (auto& u : m_users)
                if (u.id == p.users.first().id)
                    u = p.users.first();
            syncSelf();
            emit userUpdated(p.users.first());
            break;
        case TsEvent_UserLeft:
            for (int i = 0; i < m_users.size(); ++i)
                if (m_users[i].id == p.targetId) {
                    m_users.removeAt(i);
                    break;
                }
            emit userLeft(p.targetId);
            emit userListUpdated();
            break;
        case TsEvent_MessageReceived:
            emit messageReceived(p.targetId, p.text);
            break;
        case TsEvent_PokeReceived:
            emit pokeReceived(p.targetId, p.text);
            break;
        case TsEvent_MicLevel:
            emit micLevel(p.level);
            break;
        case TsEvent_Error:
            emit errorOccurred(p.text);
            break;
        case TsEvent_UserGroups:
            emit userGroupsUpdated(p.targetId);
            break;
        case TsEvent_UserPermissions:
            emit userPermissionsReceived(p.targetId,
                                         p.text.split(QLatin1Char('\n'), Qt::KeepEmptyParts));
            break;
        }
    }
}

/* 从 C ABI 同步自己的 client id，并从用户列表推导当前频道 */
void FfiBackend::syncSelf() {
    if (m_core)
        m_selfId = ts_self_id(m_core);
    if (m_selfId == 0)
        return;
    for (const auto& u : m_users) {
        if (u.id == m_selfId) {
            m_currentChannel = u.channelId;
            break;
        }
    }
}

/* ---- 命令下行 ---- */

void FfiBackend::connectToServer(const QString& address, const QString& nickname,
                                 const QString& password) {
    if (!m_core) {
        emit errorOccurred(QStringLiteral("core 未加载"));
        return;
    }
    m_connected = false;
    m_serverName.clear();
    m_channels.clear();
    m_users.clear();
    m_currentChannel = 0;
    m_selfId = 0;
    const QByteArray addr = address.toUtf8();
    const QByteArray nick = nickname.toUtf8();
    const QByteArray pw = password.toUtf8();
    ts_connect(m_core, addr.constData(), nick.constData(),
               password.isEmpty() ? nullptr : pw.constData());
}

void FfiBackend::disconnect() {
    if (m_core)
        ts_disconnect(m_core);
}

void FfiBackend::setInputMute(bool muted) {
    if (m_core)
        ts_set_input_mute(m_core, muted);
}

void FfiBackend::setOutputMute(bool muted) {
    if (m_core)
        ts_set_output_mute(m_core, muted);
}

void FfiBackend::setAway(bool away) {
    if (m_core)
        ts_set_away(m_core, away);
}

void FfiBackend::setNickname(const QString& nickname) {
    if (m_core) {
        const QByteArray n = nickname.toUtf8();
        ts_set_nickname(m_core, n.constData());
    }
}

void FfiBackend::setInputDevice(const QString& device) {
    if (!m_core)
        return;
    const QByteArray d = device.toUtf8();
    if (ts_set_audio_input_device(m_core, d.constData()) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("切换输入设备失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

void FfiBackend::setOutputDevice(const QString& device) {
    if (!m_core)
        return;
    const QByteArray d = device.toUtf8();
    if (ts_set_audio_output_device(m_core, d.constData()) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("切换输出设备失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

void FfiBackend::setGateThresholdDb(float db) {
    if (m_core)
        ts_set_gate_threshold_db(m_core, db);
}

void FfiBackend::setPttEnabled(bool enabled) {
    if (m_core)
        ts_set_ptt_enabled(m_core, enabled);
}

void FfiBackend::setPttPressed(bool pressed) {
    if (m_core)
        ts_set_ptt_pressed(m_core, pressed);
}

void FfiBackend::setNoiseReduction(bool enabled) {
    if (m_core)
        ts_set_noise_reduction(m_core, enabled);
}

void FfiBackend::setTransientSuppression(bool enabled) {
    if (m_core)
        ts_set_transient_suppression(m_core, enabled);
}

void FfiBackend::setEchoCancellation(bool enabled) {
    if (m_core)
        ts_set_echo_cancellation(m_core, enabled);
}

void FfiBackend::setDuckDb(float db) {
    if (m_core)
        ts_set_playback_duck_db(m_core, db);
}

void FfiBackend::setNotificationDir(const QString& dir) {
    if (!m_core)
        return;
    const QByteArray d = dir.toUtf8();
    ts_set_notification_dir(m_core, dir.isEmpty() ? nullptr : d.constData());
}

void FfiBackend::playNotification(const QString& event) {
    if (!m_core || event.isEmpty())
        return;
    const QByteArray e = event.toUtf8();
    ts_play_notification(m_core, e.constData());
}

void FfiBackend::setNotificationVolume(float volume) {
    if (m_core)
        ts_set_notification_volume(m_core, volume);
}

void FfiBackend::setWhisperTargets(const QList<quint64>& clientIds,
                                   const QList<quint64>& channelIds) {
    if (!m_core)
        return;
    std::vector<uint64_t> clients;
    clients.reserve(size_t(clientIds.size()));
    for (quint64 id : clientIds)
        clients.push_back(uint64_t(id));
    std::vector<uint64_t> channels;
    channels.reserve(size_t(channelIds.size()));
    for (quint64 id : channelIds)
        channels.push_back(uint64_t(id));
    if (ts_set_whisper_targets(m_core,
                               clients.empty() ? nullptr : clients.data(),
                               uint32_t(clients.size()),
                               channels.empty() ? nullptr : channels.data(),
                               uint32_t(channels.size())) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("设置私语目标失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

void FfiBackend::enterChannel(quint64 channelId, const QString& password) {
    if (!m_core)
        return;
    const QByteArray pw = password.toUtf8();
    if (ts_enter_channel(m_core, channelId,
                         password.isEmpty() ? nullptr : pw.constData()) == 0)
        m_currentChannel = channelId;
}

void FfiBackend::sendChannelMessage(const QString& text) {
    if (m_core) {
        const QByteArray t = text.toUtf8();
        ts_send_channel_message(m_core, t.constData());
    }
}

void FfiBackend::setClientDescription(quint64 clientId, const QString& text) {
    if (m_core) {
        const QByteArray t = text.toUtf8();
        ts_set_client_description(m_core, clientId, t.constData());
    }
}

void FfiBackend::poke(quint64 clientId) {
    if (m_core)
        ts_poke(m_core, clientId);
}

void FfiBackend::sendPrivateMessage(quint64 clientId, const QString& text) {
    if (m_core) {
        const QByteArray t = text.toUtf8();
        ts_send_private_message(m_core, clientId, t.constData());
    }
}

void FfiBackend::setUserVolume(quint64 clientId, float db) {
    if (m_core)
        ts_set_user_volume(m_core, clientId, db);
}

void FfiBackend::muteUser(quint64 clientId, bool muted) {
    if (m_core)
        ts_mute_user(m_core, clientId, muted);
}

void FfiBackend::kickUser(quint64 clientId, const QString& reason) {
    if (m_core) {
        const QByteArray r = reason.toUtf8();
        ts_kick_user(m_core, clientId, reason.isEmpty() ? nullptr : r.constData());
    }
}

void FfiBackend::banUser(quint64 clientId, const QString& reason) {
    if (m_core) {
        const QByteArray r = reason.toUtf8();
        ts_ban_user(m_core, clientId, reason.isEmpty() ? nullptr : r.constData());
    }
}

void FfiBackend::createChannel(const QString& name, quint64 parentId) {
    if (m_core) {
        const QByteArray n = name.toUtf8();
        ts_create_channel(m_core, n.constData(), parentId);
    }
}

void FfiBackend::deleteChannel(quint64 channelId) {
    if (m_core)
        ts_delete_channel(m_core, channelId);
}

void FfiBackend::editChannel(quint64 channelId, const QString& name,
                             const QString& topic, const QString& password) {
    if (!m_core)
        return;
    /* null QString = 保持不变；空字符串 = 清除（仅密码有"清除"语义） */
    const QByteArray n = name.toUtf8();
    const QByteArray t = topic.toUtf8();
    const QByteArray p = password.toUtf8();
    if (ts_edit_channel(m_core, channelId,
                        name.isNull() ? nullptr : n.constData(),
                        topic.isNull() ? nullptr : t.constData(),
                        password.isNull() ? nullptr : p.constData()) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("编辑频道失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

/* ---- 组与权限（M3） ---- */

QList<TsGroupInfo> FfiBackend::serverGroups() const {
    return m_core ? parseGroups(ts_server_groups(m_core)) : QList<TsGroupInfo>{};
}

QList<TsGroupInfo> FfiBackend::channelGroups() const {
    return m_core ? parseGroups(ts_channel_groups(m_core)) : QList<TsGroupInfo>{};
}

QList<TsGroupInfo> FfiBackend::userServerGroups(quint64 clientId) const {
    if (!m_core)
        return {};
    const char* raw = ts_user_server_groups(m_core, clientId);
    return parseGroups(raw);
}

TsGroupInfo FfiBackend::userChannelGroup(quint64 clientId) const {
    TsGroupInfo g; /* id 0 = 无 */
    if (!m_core)
        return g;
    const char* raw = ts_user_channel_group(m_core, clientId);
    const QList<TsGroupInfo> list = parseGroups(raw);
    return list.isEmpty() ? g : list.first();
}

void FfiBackend::setUserServerGroup(quint64 clientId, quint64 groupId, bool add) {
    if (!m_core)
        return;
    if (ts_set_user_server_group(m_core, clientId, groupId, add) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred((add ? QStringLiteral("添加服务器组失败：%1")
                                : QStringLiteral("移除服务器组失败：%1"))
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

void FfiBackend::setUserChannelGroup(quint64 clientId, quint64 groupId) {
    if (!m_core)
        return;
    if (ts_set_user_channel_group(m_core, clientId, groupId) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("设置频道组失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

void FfiBackend::requestUserPermissions(quint64 clientId) {
    if (!m_core)
        return;
    if (ts_request_user_permissions(m_core, clientId) != 0) {
        const char* err = ts_last_error(m_core);
        emit errorOccurred(QStringLiteral("请求权限失败：%1")
                               .arg(err ? QString::fromUtf8(err) : QStringLiteral("未知错误")));
    }
}

/* ---- 多身份（M3） ---- */

QStringList FfiBackend::identities() const {
    if (!m_core)
        return {};
    const char* raw = ts_identities(m_core);
    if (!raw)
        return {};
    return QString::fromUtf8(raw).split(QLatin1Char('\n'), Qt::SkipEmptyParts);
}

QString FfiBackend::activeIdentity() const {
    if (!m_core)
        return {};
    const char* raw = ts_identity_active(m_core);
    return raw ? QString::fromUtf8(raw) : QString();
}

QString FfiBackend::identityUid(const QString& name) {
    if (!m_core)
        return {};
    const QByteArray n = name.toUtf8();
    /* 指针在下次身份调用前有效，立刻拷贝 */
    const char* raw = ts_identity_uid(m_core, n.constData());
    return raw ? QString::fromUtf8(raw) : QString();
}

void FfiBackend::selectIdentity(const QString& name) {
    if (!m_core)
        return;
    const QByteArray n = name.toUtf8();
    if (ts_identity_select(m_core, n.constData()) == 0)
        emit identitiesUpdated();
}

void FfiBackend::createIdentity(const QString& name) {
    if (!m_core)
        return;
    const QByteArray n = name.toUtf8();
    if (ts_identity_create(m_core, n.constData()) == 0)
        emit identitiesUpdated();
}

void FfiBackend::deleteIdentity(const QString& name) {
    if (!m_core)
        return;
    const QByteArray n = name.toUtf8();
    if (ts_identity_delete(m_core, n.constData()) == 0)
        emit identitiesUpdated();
}

#endif /* TOMOSPEAK_WITH_CORE */

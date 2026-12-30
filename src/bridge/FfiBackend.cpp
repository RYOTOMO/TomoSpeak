#ifdef TOMOSPEAK_WITH_CORE
#include "FfiBackend.h"
#include <QMetaObject>
#include <QRegularExpression>

namespace {
QString safeText(const char* s) {
    return s ? QString::fromUtf8(s) : QString();
}
} // namespace

FfiBackend::FfiBackend(QObject* parent) : TsBackend(parent) {
    m_core = ts_core_create(&FfiBackend::onEvent, this);
    if (!m_core) {
        qWarning("FfiBackend: ts_core_create failed");
        emit errorOccurred(QStringLiteral("Rust core 初始化失败"));
        return;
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

void FfiBackend::enterChannel(quint64 channelId) {
    if (m_core && ts_enter_channel(m_core, channelId) == 0)
        m_currentChannel = channelId;
}

void FfiBackend::sendChannelMessage(const QString& text) {
    if (m_core) {
        const QByteArray t = text.toUtf8();
        ts_send_channel_message(m_core, t.constData());
    }
}

void FfiBackend::sendPrivateMessage(quint64 clientId, const QString& text) {
    if (m_core) {
        const QByteArray t = text.toUtf8();
        ts_send_private_message(m_core, clientId, t.constData());
    }
}

void FfiBackend::poke(quint64 clientId) {
    if (m_core)
        ts_poke(m_core, clientId);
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

#endif /* TOMOSPEAK_WITH_CORE */

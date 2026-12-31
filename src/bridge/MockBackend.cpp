#include "MockBackend.h"
#include <QRandomGenerator>

static TsChannelInfo makeChannel(quint64 id, quint64 parent, int order,
                                 const QString& name, bool pw = false) {
    TsChannelInfo c;
    c.id = id;
    c.parentId = parent;
    c.order = order;
    c.name = name;
    c.hasPassword = pw;
    return c;
}

MockBackend::MockBackend(QObject* parent) : TsBackend(parent) {
    seedData();

    connect(&m_connectTimer, &QTimer::timeout, this, [this] {
        m_connectTimer.stop();
        if (m_address.isEmpty()) {
            emit connectFailed(QStringLiteral("地址为空"));
            return;
        }
        m_connected = true;
        emit connected(m_serverName);
        emit channelListUpdated();
        emit userListUpdated();
    });

    /* 随机切换某个用户的说话状态，驱动头像高亮 */
    connect(&m_talkTimer, &QTimer::timeout, this, [this] {
        if (m_users.isEmpty())
            return;
        auto& u = m_users[QRandomGenerator::global()->bounded(m_users.size())];
        u.talking = !u.talking;
        emit userUpdated(u);
    });
    m_talkTimer.start(1400);

    /* 模拟麦克风输入电平 */
    connect(&m_levelTimer, &QTimer::timeout, this, [this] {
        const float t = m_levelTimer.interval() * 0.0f;
        Q_UNUSED(t);
        const float noise = QRandomGenerator::global()->generateDouble();
        emit micLevel(qBound(0.0f, 0.35f + noise * 0.4f, 1.0f));
    });
    m_levelTimer.start(90);

    m_inputDevices = {QStringLiteral("耳机式麦克风 (2- DualSense Wireless Controller)"),
                      QStringLiteral("USB 麦克风 (Blue Yeti)"),
                      QStringLiteral("笔记本内置麦克风")};
    m_outputDevices = {QStringLiteral("默认输出 (DualSense Wireless Controller)"),
                       QStringLiteral("耳机 (WH-1000XM5)"),
                       QStringLiteral("显示器音箱 (HDMI)")};

    /* M3 假数据：组与身份 */
    auto makeGroup = [](quint64 id, const QString& name) {
        TsGroupInfo g;
        g.id = id;
        g.name = name;
        return g;
    };
    m_serverGroups << makeGroup(1, QStringLiteral("普通成员"))
                   << makeGroup(2, QStringLiteral("版主"))
                   << makeGroup(3, QStringLiteral("服务器管理员"))
                   << makeGroup(4, QStringLiteral("访客"))
                   << makeGroup(5, QStringLiteral("音乐电台 DJ"));
    m_channelGroups << makeGroup(6, QStringLiteral("频道管理员"))
                    << makeGroup(7, QStringLiteral("频道操作员"))
                    << makeGroup(8, QStringLiteral("访客"));
    for (const TsUserInfo& u : m_users) {
        if (u.id == m_selfId) {
            m_userServerGroups[u.id] = {1, 3};
            m_userChannelGroup[u.id] = 6;
        } else {
            m_userServerGroups[u.id] = {1};
            m_userChannelGroup[u.id] = 8;
        }
    }
    m_identities = {QStringLiteral("主身份"), QStringLiteral("小号")};
    m_activeIdentity = QStringLiteral("主身份");
    m_identityUids[QStringLiteral("主身份")] = QStringLiteral("uA0U7t4PBxdJ5TLnarsOHQh4/tY=");
    m_identityUids[QStringLiteral("小号")] = QStringLiteral("ZGVtbz09PQ==fakeuidfakeuid=");
}

MockBackend::~MockBackend() = default;

void MockBackend::seedData() {
    m_channels << makeChannel(1, 0, 0, QStringLiteral("大厅"))
               << makeChannel(2, 0, 1, QStringLiteral("游戏一区"))
               << makeChannel(3, 0, 2, QStringLiteral("游戏二区"))
               << makeChannel(4, 0, 3, QStringLiteral("闲聊"))
               << makeChannel(5, 0, 4, QStringLiteral("AFK"))
               << makeChannel(6, 0, 5, QStringLiteral("会议房"), true)
               << makeChannel(7, 0, 6, QStringLiteral("音乐电台"))
               << makeChannel(8, 0, 7, QStringLiteral("自习室"))
               << makeChannel(9, 0, 8, QStringLiteral("树洞"))
               << makeChannel(10, 0, 9, QStringLiteral("临时房间"))
               << makeChannel(11, 2, 0, QStringLiteral("英雄联盟"))
               << makeChannel(12, 2, 1, QStringLiteral("CS2"))
               << makeChannel(13, 11, 0, QStringLiteral("排位车队"))
               << makeChannel(14, 11, 1, QStringLiteral("大乱斗"))
               << makeChannel(15, 3, 0, QStringLiteral("暗黑破坏神 IV"));

    const QStringList nicks = {QStringLiteral("Arch"),  QStringLiteral("小明"),
                               QStringLiteral("zephyr"), QStringLiteral("Nova"),
                               QStringLiteral("桃子"),   QStringLiteral("K.O."),
                               QStringLiteral("Luna")};
    quint64 uid = 1;
    quint64 chan = 1;
    for (const QString& n : nicks) {
        TsUserInfo u;
        u.id = uid++;
        u.channelId = chan;
        u.nickname = n;
        m_users << u;
        if (uid % 3 == 0)
            chan = 4;
    }
    m_selfId = uid;
    TsUserInfo self;
    self.id = m_selfId;
    self.channelId = 1;
    self.nickname = QStringLiteral("我");
    m_users << self;

    for (auto& c : m_channels) {
        for (const auto& u : m_users)
            if (u.channelId == c.id)
                c.userCount++;
        /* 大厅预置几个人，方便看头像列 */
        if (c.id == 1 && c.userCount == 0)
            c.userCount = 1;
    }
}

TsUserInfo* MockBackend::findUser(quint64 id) {
    for (auto& u : m_users)
        if (u.id == id)
            return &u;
    return nullptr;
}

void MockBackend::connectToServer(const QString& address, const QString& nickname,
                                  const QString& password) {
    Q_UNUSED(password);
    m_address = address;
    m_serverName = QStringLiteral("Tomospeak 测试服");
    if (nickname.isEmpty())
        m_serverName = address;
    if (!m_connected)
        m_connectTimer.start(700);
}

void MockBackend::disconnect() {
    if (!m_connected)
        return;
    m_connected = false;
    m_whisperClients.clear();
    m_whisperChannels.clear();
    for (auto& u : m_users)
        u.whispering = false;
    emit disconnected(QStringLiteral("手动断开"));
}

void MockBackend::setInputMute(bool muted) { m_inputMuted = muted; }
void MockBackend::setOutputMute(bool muted) { m_outputMuted = muted; }

void MockBackend::setAway(bool away) {
    if (auto* u = findUser(m_selfId)) {
        u->away = away;
        emit userUpdated(*u);
    }
}

void MockBackend::setNickname(const QString& nickname) {
    if (auto* u = findUser(m_selfId)) {
        u->nickname = nickname;
        emit userUpdated(*u);
        emit userListUpdated();
    }
}

void MockBackend::enterChannel(quint64 channelId, const QString& password) {
    Q_UNUSED(password);
    bool found = false;
    for (auto& c : m_channels) {
        const bool was = c.userCount;
        if (c.id == channelId)
            found = true;
        Q_UNUSED(was);
    }
    if (!found)
        return;
    m_currentChannel = channelId;
    for (auto& c : m_channels)
        c.userCount = 0;
    for (const auto& u : m_users)
        for (auto& c : m_channels)
            if (c.id == u.channelId)
                c.userCount++;
    emit channelListUpdated();
    emit userListUpdated();
}

void MockBackend::sendChannelMessage(const QString& text) {
    emit messageReceived(m_selfId, text);
}

void MockBackend::poke(quint64 clientId) {
    QTimer::singleShot(400, this, [this, clientId] {
        /* 对方收到戳一戳后回戳一个，验证 UI 链路 */
        if (auto* u = findUser(clientId))
            emit pokeReceived(clientId,
                              QStringLiteral("%1 戳了戳你").arg(u->nickname));
    });
}

void MockBackend::sendPrivateMessage(quint64 clientId, const QString& text) {
    /* 模拟对方回一句，验证私聊窗口链路 */
    QTimer::singleShot(600, this, [this, clientId, text] {
        if (auto* u = findUser(clientId))
            emit messageReceived(clientId,
                                 QStringLiteral("收到：「%1」（模拟回复）").arg(text));
    });
}

void MockBackend::simulateIncomingMessage(quint64 clientId, const QString& text) {
    emit messageReceived(clientId, text);
}

void MockBackend::setUserVolume(quint64 clientId, float db) { m_volumes[clientId] = db; }
void MockBackend::muteUser(quint64 clientId, bool muted) { m_mutedLocally[clientId] = muted; }

void MockBackend::kickUser(quint64 clientId, const QString& reason) {
    for (int i = 0; i < m_users.size(); ++i) {
        if (m_users[i].id == clientId && clientId != m_selfId) {
            emit userLeft(clientId);
            m_users.removeAt(i);
            emit userListUpdated();
            emit channelListUpdated();
            return;
        }
    }
    emit errorOccurred(reason.isEmpty() ? QStringLiteral("踢出失败") : reason);
}

void MockBackend::banUser(quint64 clientId, const QString& reason) {
    kickUser(clientId, reason);
}

void MockBackend::createChannel(const QString& name, quint64 parentId) {
    m_channels << makeChannel(m_nextId++, parentId, 99, name);
    emit channelListUpdated();
}

void MockBackend::deleteChannel(quint64 channelId) {
    for (int i = 0; i < m_channels.size(); ++i) {
        if (m_channels[i].id == channelId) {
            m_channels.removeAt(i);
            emit channelListUpdated();
            return;
        }
    }
}

void MockBackend::setClientDescription(quint64 clientId, const QString& text) {
    Q_UNUSED(clientId);
    Q_UNUSED(text);
}

void MockBackend::editChannel(quint64 channelId, const QString& name,
                              const QString& topic, const QString& password) {
    for (auto& c : m_channels) {
        if (c.id != channelId)
            continue;
        if (!name.isNull() && !name.isEmpty())
            c.name = name;
        Q_UNUSED(topic);
        if (!password.isNull())
            c.hasPassword = !password.isEmpty();
        emit channelListUpdated();
        return;
    }
}

QList<TsGroupInfo> MockBackend::userServerGroups(quint64 clientId) const {
    QList<TsGroupInfo> out;
    for (quint64 id : m_userServerGroups.value(clientId))
        for (const TsGroupInfo& g : m_serverGroups)
            if (g.id == id)
                out << g;
    return out;
}

TsGroupInfo MockBackend::userChannelGroup(quint64 clientId) const {
    const quint64 id = m_userChannelGroup.value(clientId, 0);
    for (const TsGroupInfo& g : m_channelGroups)
        if (g.id == id)
            return g;
    return TsGroupInfo{};
}

void MockBackend::setUserServerGroup(quint64 clientId, quint64 groupId, bool add) {
    QList<quint64>& list = m_userServerGroups[clientId];
    if (add) {
        if (!list.contains(groupId))
            list << groupId;
    } else {
        list.removeAll(groupId);
    }
    emit userGroupsUpdated(clientId);
}

void MockBackend::setUserChannelGroup(quint64 clientId, quint64 groupId) {
    m_userChannelGroup[clientId] = groupId;
    emit userGroupsUpdated(clientId);
}

void MockBackend::setWhisperTargets(const QList<quint64>& clientIds,
                                    const QList<quint64>& channelIds) {
    m_whisperClients = clientIds;
    m_whisperChannels = channelIds;
    /* 演示用：把第一个目标用户标记为“私语中”，让界面能看到入站徽标 */
    quint64 demoId = 0;
    for (quint64 id : clientIds) {
        if (id != m_selfId && findUser(id)) {
            demoId = id;
            break;
        }
    }
    if (demoId == 0) {
        for (quint64 channelId : channelIds) {
            for (const auto& u : m_users) {
                if (u.channelId == channelId && u.id != m_selfId) {
                    demoId = u.id;
                    break;
                }
            }
            if (demoId != 0)
                break;
        }
    }
    for (auto& u : m_users) {
        const bool want = (u.id == demoId);
        if (u.whispering == want)
            continue;
        u.whispering = want;
        emit userUpdated(u);
    }
}

void MockBackend::requestUserPermissions(quint64 clientId) {
    QStringList rows;
    if (clientId == m_selfId) {
        rows << QStringLiteral("b_client_info_create = 100")
             << QStringLiteral("b_client_channel_textmessage_send = 75")
             << QStringLiteral("i_client_needed_serverquery_view_power = 75 (skip)")
             << QStringLiteral("b_virtualserver_info_view = 100")
             << QStringLiteral("b_client_modify_description = 75");
    }
    emit userPermissionsReceived(clientId, rows);
}

QString MockBackend::identityUid(const QString& name) {
    return m_identityUids.value(name);
}

void MockBackend::selectIdentity(const QString& name) {
    if (!m_identities.contains(name))
        return;
    m_activeIdentity = name;
    emit identitiesUpdated();
}

void MockBackend::createIdentity(const QString& name) {
    if (name.isEmpty() || m_identities.contains(name))
        return;
    m_identities << name;
    m_activeIdentity = name;
    m_identityUids[name] = QStringLiteral("bmV3aWRlbnRpdHlmYWtldWlkZmFrZQ==");
    emit identitiesUpdated();
}

void MockBackend::deleteIdentity(const QString& name) {
    if (m_identities.size() <= 1 || !m_identities.contains(name))
        return;
    m_identities.removeAll(name);
    m_identityUids.remove(name);
    if (m_activeIdentity == name)
        m_activeIdentity = m_identities.first();
    emit identitiesUpdated();
}

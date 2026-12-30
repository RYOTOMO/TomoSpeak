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

void MockBackend::enterChannel(quint64 channelId) {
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

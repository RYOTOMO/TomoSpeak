#pragma once
#include "bridge/TsBackend.h"
#include <QHash>
#include <QTimer>

/* 假数据后端：连接延迟、随机说话状态、模拟麦克风电平，
 * 用于在 Rust core 完成前开发与迭代 UI。 */
class MockBackend : public TsBackend {
    Q_OBJECT
public:
    explicit MockBackend(QObject* parent = nullptr);
    ~MockBackend() override;

    void connectToServer(const QString& address, const QString& nickname,
                         const QString& password) override;
    void disconnect() override;
    bool isConnected() const override { return m_connected; }
    QString serverName() const override { return m_serverName; }

    void setInputMute(bool muted) override;
    void setOutputMute(bool muted) override;
    void setAway(bool away) override;
    void setNickname(const QString& nickname) override;

    QStringList inputDevices() const override { return m_inputDevices; }
    QStringList outputDevices() const override { return m_outputDevices; }
    void setInputDevice(const QString& device) override { m_inputDevice = device; }
    void setOutputDevice(const QString& device) override { m_outputDevice = device; }
    void setGateThresholdDb(float db) override { m_gateDb = db; }
    void setPttEnabled(bool enabled) override { m_pttEnabled = enabled; }
    void setPttPressed(bool pressed) override { m_pttPressed = pressed; }
    void setNoiseReduction(bool enabled) override { m_dspNoise = enabled; }
    void setTransientSuppression(bool enabled) override { m_dspTransient = enabled; }
    void setEchoCancellation(bool enabled) override { m_dspEcho = enabled; }
    void setDuckDb(float db) override { m_duckDb = db; }
    void setNotificationDir(const QString& dir) override { m_notifyDir = dir; }
    void playNotification(const QString& event) override { Q_UNUSED(event); }
    void setNotificationVolume(float volume) override { m_notifyVolume = volume; }
    void setWhisperTargets(const QList<quint64>& clientIds,
                           const QList<quint64>& channelIds) override;

    QList<TsChannelInfo> channels() const override { return m_channels; }
    QList<TsUserInfo> users() const override { return m_users; }
    quint64 currentChannel() const override { return m_currentChannel; }
    quint64 selfId() const override { return m_selfId; }

    QList<TsGroupInfo> serverGroups() const override { return m_serverGroups; }
    QList<TsGroupInfo> channelGroups() const override { return m_channelGroups; }
    QList<TsGroupInfo> userServerGroups(quint64 clientId) const override;
    TsGroupInfo userChannelGroup(quint64 clientId) const override;

    QStringList identities() const override { return m_identities; }
    QString activeIdentity() const override { return m_activeIdentity; }
    QString identityUid(const QString& name) override;
    void selectIdentity(const QString& name) override;
    void createIdentity(const QString& name) override;
    void deleteIdentity(const QString& name) override;

    void enterChannel(quint64 channelId, const QString& password = QString()) override;
    void sendChannelMessage(const QString& text) override;
    void setClientDescription(quint64 clientId, const QString& text) override;
    void poke(quint64 clientId) override;
    void sendPrivateMessage(quint64 clientId, const QString& text) override;
    /* 仅用于 UI 测试：模拟对方发来一条私聊消息 */
    void simulateIncomingMessage(quint64 clientId, const QString& text);
    void setUserVolume(quint64 clientId, float db) override;
    void muteUser(quint64 clientId, bool muted) override;
    void kickUser(quint64 clientId, const QString& reason) override;
    void banUser(quint64 clientId, const QString& reason) override;
    void createChannel(const QString& name, quint64 parentId) override;
    void deleteChannel(quint64 channelId) override;
    void editChannel(quint64 channelId, const QString& name,
                     const QString& topic, const QString& password) override;
    void setUserServerGroup(quint64 clientId, quint64 groupId, bool add) override;
    void setUserChannelGroup(quint64 clientId, quint64 groupId) override;
    void requestUserPermissions(quint64 clientId) override;

private:
    void seedData();
    TsUserInfo* findUser(quint64 id);

    bool m_connected = false;
    QString m_serverName;
    QString m_address;
    QTimer m_connectTimer;
    QTimer m_talkTimer;
    QTimer m_levelTimer;
    QTimer m_eventTimer;

    QList<TsChannelInfo> m_channels;
    QList<TsUserInfo> m_users;
    QHash<quint64, float> m_volumes;
    QHash<quint64, bool> m_mutedLocally;
    /* M3 组与身份的假数据 */
    QList<TsGroupInfo> m_serverGroups;
    QList<TsGroupInfo> m_channelGroups;
    QHash<quint64, QList<quint64>> m_userServerGroups;
    QHash<quint64, quint64> m_userChannelGroup;
    QStringList m_identities;
    QString m_activeIdentity;
    QHash<QString, QString> m_identityUids;
    quint64 m_nextId = 100;
    quint64 m_selfId = 1;
    quint64 m_currentChannel = 1;
    QStringList m_inputDevices;
    QStringList m_outputDevices;
    QString m_inputDevice;
    QString m_outputDevice;
    bool m_inputMuted = false;
    bool m_outputMuted = false;
    float m_gateDb = -30.f;
    bool m_pttEnabled = false;
    bool m_pttPressed = false;
    bool m_dspNoise = true;
    bool m_dspTransient = true;
    bool m_dspEcho = false;
    float m_duckDb = 0.f;
    QString m_notifyDir;
    float m_notifyVolume = 1.f;
    QList<quint64> m_whisperClients;
    QList<quint64> m_whisperChannels;
};

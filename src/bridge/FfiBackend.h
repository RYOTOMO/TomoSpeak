/* FfiBackend — 通过 core/include/tomospeak.h 的 C ABI 驱动 Rust core。
 * 事件回调在 Rust 线程触发：这里只做深拷贝入队，再通过
 * QMetaObject::invokeMethod 排队到 GUI 线程发 Qt 信号。
 * 仅在 TOMOSPEAK_WITH_CORE=1（CMake 开关打开）时编译。 */
#pragma once
#ifdef TOMOSPEAK_WITH_CORE
#include "bridge/TsBackend.h"
#include "tomospeak.h"
#include <QMutex>
#include <QQueue>

class FfiBackend : public TsBackend {
    Q_OBJECT
public:
    explicit FfiBackend(QObject* parent = nullptr);
    ~FfiBackend() override;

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
    void setInputDevice(const QString& device) override;
    void setOutputDevice(const QString& device) override;
    void setGateThresholdDb(float db) override;
    void setPttEnabled(bool enabled) override;
    void setPttPressed(bool pressed) override;
    void setNoiseReduction(bool enabled) override;
    void setTransientSuppression(bool enabled) override;
    void setEchoCancellation(bool enabled) override;
    void setDuckDb(float db) override;
    void setNotificationDir(const QString& dir) override;
    void playNotification(const QString& event) override;
    void setNotificationVolume(float volume) override;
    void setWhisperTargets(const QList<quint64>& clientIds,
                           const QList<quint64>& channelIds) override;

    QList<TsChannelInfo> channels() const override { return m_channels; }
    QList<TsUserInfo> users() const override { return m_users; }
    quint64 currentChannel() const override { return m_currentChannel; }
    quint64 selfId() const override { return m_selfId; }

    QList<TsGroupInfo> serverGroups() const override;
    QList<TsGroupInfo> channelGroups() const override;
    QList<TsGroupInfo> userServerGroups(quint64 clientId) const override;
    TsGroupInfo userChannelGroup(quint64 clientId) const override;

    QStringList identities() const override;
    QString activeIdentity() const override;
    QString identityUid(const QString& name) override;
    void selectIdentity(const QString& name) override;
    void createIdentity(const QString& name) override;
    void deleteIdentity(const QString& name) override;

    void enterChannel(quint64 channelId, const QString& password = QString()) override;
    void sendChannelMessage(const QString& text) override; /* 已弃用，仅占位 */
    void setClientDescription(quint64 clientId, const QString& text) override;
    void poke(quint64 clientId) override;
    void sendPrivateMessage(quint64 clientId, const QString& text) override;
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
    struct Pending {
        TsEventKind kind;
        QString text;
        quint64 targetId = 0;
        float level = 0.f;
        QList<TsChannelInfo> channels;
        QList<TsUserInfo> users;
    };
    static void onEvent(const TsEvent* e, void* userdata);
    void drain();
    void syncSelf();

    TsCore* m_core = nullptr;
    QMutex m_mutex;
    QQueue<Pending> m_queue;

    bool m_connected = false;
    QString m_serverName;
    QList<TsChannelInfo> m_channels;
    QList<TsUserInfo> m_users;
    quint64 m_currentChannel = 0;
    quint64 m_selfId = 0;
    QStringList m_inputDevices{QStringLiteral("default")};
    QStringList m_outputDevices{QStringLiteral("default")};
};

#endif /* TOMOSPEAK_WITH_CORE */

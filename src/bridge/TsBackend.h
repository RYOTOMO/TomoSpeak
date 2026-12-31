/*
 * TsBackend — UI 侧的后端抽象接口。
 * MockBackend 用假数据实现它；等 Rust core 交付后，FfiBackend 通过
 * core/include/tomospeak.h 的 C ABI 实现同一个接口，UI 代码零改动。
 */
#pragma once
#include <QObject>
#include <QString>
#include <QList>

struct TsChannelInfo {
    quint64 id = 0;
    quint64 parentId = 0;
    int order = 0;
    quint32 userCount = 0;
    bool hasPassword = false;
    QString name;
};
struct TsUserInfo {
    quint64 id = 0;
    quint64 channelId = 0;
    QString nickname;
    bool inputMuted = false;
    bool outputMuted = false;
    bool away = false;
    bool talking = false;
    bool whispering = false; /* 正在发送私语/定向语音（M5） */
};
struct TsGroupInfo {
    quint64 id = 0;
    QString name;
};

Q_DECLARE_METATYPE(TsChannelInfo)
Q_DECLARE_METATYPE(TsUserInfo)
Q_DECLARE_METATYPE(TsGroupInfo)

class TsBackend : public QObject {
    Q_OBJECT
public:
    using QObject::QObject;
    virtual ~TsBackend() = default;

    virtual void connectToServer(const QString& address, const QString& nickname,
                                 const QString& password) = 0;
    virtual void disconnect() = 0;
    virtual bool isConnected() const = 0;
    virtual QString serverName() const = 0;

    virtual void setInputMute(bool muted) = 0;
    virtual void setOutputMute(bool muted) = 0;
    virtual void setAway(bool away) = 0;
    virtual void setNickname(const QString& nickname) = 0;

    virtual QStringList inputDevices() const = 0;
    virtual QStringList outputDevices() const = 0;
    virtual void setInputDevice(const QString& device) = 0;
    virtual void setOutputDevice(const QString& device) = 0;

    /* 音量门 / 按键说话（M2 音频） */
    virtual void setGateThresholdDb(float db) = 0;
    virtual void setPttEnabled(bool enabled) = 0;
    virtual void setPttPressed(bool pressed) = 0;

    virtual QList<TsChannelInfo> channels() const = 0;
    virtual QList<TsUserInfo> users() const = 0;
    virtual quint64 currentChannel() const = 0;
    virtual quint64 selfId() const = 0;

    /* 服务器/频道用户组（M3） */
    virtual QList<TsGroupInfo> serverGroups() const = 0;
    virtual QList<TsGroupInfo> channelGroups() const = 0;
    virtual QList<TsGroupInfo> userServerGroups(quint64 clientId) const = 0;
    /* 用户在当前频道的频道组；id 0 = 无 */
    virtual TsGroupInfo userChannelGroup(quint64 clientId) const = 0;

    /* 多身份管理（M3） */
    virtual QStringList identities() const = 0;
    virtual QString activeIdentity() const = 0;
    virtual QString identityUid(const QString& name) = 0;
    virtual void selectIdentity(const QString& name) = 0;
    virtual void createIdentity(const QString& name) = 0;
    virtual void deleteIdentity(const QString& name) = 0;

    /* DSP 处理开关（M4）；duckDb = 我方说话时对方声音衰减 dB（0 = 关） */
    virtual void setNoiseReduction(bool enabled) = 0;
    virtual void setTransientSuppression(bool enabled) = 0;
    virtual void setEchoCancellation(bool enabled) = 0;
    virtual void setDuckDb(float db) = 0;

    /* 通知音效（M4）：TeamSpeak 音效包目录（空 = 关闭）与事件播放 */
    virtual void setNotificationDir(const QString& dir) = 0;
    virtual void playNotification(const QString& event) = 0;
    /* 通知音效音量（0..1，M4） */
    virtual void setNotificationVolume(float volume) = 0;

    /* 私语目标（M5）：空列表 = 普通频道语音；clientIds 与 channelIds 可同时使用 */
    virtual void setWhisperTargets(const QList<quint64>& clientIds,
                                   const QList<quint64>& channelIds) = 0;

public slots:
    virtual void enterChannel(quint64 channelId, const QString& password = QString()) = 0;
    /* NOTE: 频道文字聊天已弃用；此方法仅保留接口占位，UI 不应调用。 */
    virtual void sendChannelMessage(const QString& text) = 0;
    /* 修改客户端简介；clientId 0 = 自己 */
    virtual void setClientDescription(quint64 clientId, const QString& text) = 0;
    virtual void poke(quint64 clientId) = 0;
    virtual void sendPrivateMessage(quint64 clientId, const QString& text) = 0;
    virtual void setUserVolume(quint64 clientId, float db) = 0;
    virtual void muteUser(quint64 clientId, bool muted) = 0;
    virtual void kickUser(quint64 clientId, const QString& reason) = 0;
    virtual void banUser(quint64 clientId, const QString& reason) = 0;
    virtual void createChannel(const QString& name, quint64 parentId) = 0;
    virtual void deleteChannel(quint64 channelId) = 0;
    /* name/topic/password 为 null QString 时保持不变；空密码 = 清除密码 */
    virtual void editChannel(quint64 channelId, const QString& name,
                             const QString& topic, const QString& password) = 0;
    /* 组管理（M3） */
    virtual void setUserServerGroup(quint64 clientId, quint64 groupId, bool add) = 0;
    virtual void setUserChannelGroup(quint64 clientId, quint64 groupId) = 0;
    /* 异步请求用户显式权限 → userPermissions 信号 */
    virtual void requestUserPermissions(quint64 clientId) = 0;

signals:
    void connected(QString serverName);
    void connectFailed(QString reason);
    void disconnected(QString reason);
    void serverUpdated(QString name);
    void channelListUpdated();
    void userListUpdated();
    void userUpdated(TsUserInfo user);
    void userLeft(quint64 id);
    void messageReceived(quint64 senderId, QString text);
    void pokeReceived(quint64 senderId, QString text);
    void micLevel(float level);   /* 0..1 */
    void errorOccurred(QString text);
    /* M3 */
    void userGroupsUpdated(quint64 clientId);
    void userPermissionsReceived(quint64 clientId, QStringList rows);
    void identitiesUpdated();
};

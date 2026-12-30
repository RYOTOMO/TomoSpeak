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
};

Q_DECLARE_METATYPE(TsChannelInfo)
Q_DECLARE_METATYPE(TsUserInfo)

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

public slots:
    virtual void enterChannel(quint64 channelId) = 0;
    /* NOTE: 频道文字聊天已弃用；此方法仅保留接口占位，UI 不应调用。 */
    virtual void sendChannelMessage(const QString& text) = 0;
    virtual void poke(quint64 clientId) = 0;
    virtual void setUserVolume(quint64 clientId, float db) = 0;
    virtual void muteUser(quint64 clientId, bool muted) = 0;
    virtual void kickUser(quint64 clientId, const QString& reason) = 0;
    virtual void banUser(quint64 clientId, const QString& reason) = 0;
    virtual void createChannel(const QString& name, quint64 parentId) = 0;
    virtual void deleteChannel(quint64 channelId) = 0;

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
};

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

    QList<TsChannelInfo> channels() const override { return m_channels; }
    QList<TsUserInfo> users() const override { return m_users; }
    quint64 currentChannel() const override { return m_currentChannel; }
    quint64 selfId() const override { return m_selfId; }

    void enterChannel(quint64 channelId) override;
    void sendChannelMessage(const QString& text) override;
    void poke(quint64 clientId) override;
    void setUserVolume(quint64 clientId, float db) override;
    void muteUser(quint64 clientId, bool muted) override;
    void kickUser(quint64 clientId, const QString& reason) override;
    void banUser(quint64 clientId, const QString& reason) override;
    void createChannel(const QString& name, quint64 parentId) override;
    void deleteChannel(quint64 channelId) override;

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
};

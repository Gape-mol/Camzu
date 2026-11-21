package com.camzu.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.os.IBinder

/**
 * Servicio en primer plano que alojará la cámara, el encoder H.264 y el
 * cliente TCP. La transmisión se implementa en el siguiente paso del hito 1;
 * ahora solo mantiene la notificación persistente.
 */
class StreamService : Service() {

    override fun onBind(intent: Intent): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        createChannel()
        startForeground(NOTIFICATION_ID, buildNotification())
        // TODO(hito 1): iniciar CameraX + MediaCodec + cliente TCP aquí.
        return START_STICKY
    }

    private fun createChannel() {
        val manager = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            "Transmisión Camzu",
            NotificationManager.IMPORTANCE_LOW,
        ).apply { description = "La cámara se está compartiendo con el computador" }
        manager.createNotificationChannel(channel)
    }

    private fun buildNotification(): Notification =
        Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("Camzu")
            .setContentText("Vista previa activa")
            .setSmallIcon(android.R.drawable.ic_menu_camera)
            .setOngoing(true)
            .build()

    private companion object {
        const val CHANNEL_ID = "camzu_stream"
        const val NOTIFICATION_ID = 1
    }
}

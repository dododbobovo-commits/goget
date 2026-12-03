package com.goget.desktop

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

/**
 * Keeps GoGet alive while builds are being sent or received: Android would otherwise freeze the
 * process a few minutes after the screen goes off and every transfer would stall.
 * A foreground service (type dataSync) with an ongoing notification, plus a partial wake lock and
 * a Wi-Fi lock so the radio does not drop to power-save mid-transfer. Started and stopped by
 * [KeepAlivePlugin] when the node reports that transfers start or end.
 */
class TransferService : Service() {
  private var wake: PowerManager.WakeLock? = null
  private var wifi: WifiManager.WifiLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val n = notification(intent?.getStringExtra(EXTRA_TEXT) ?: "Идёт передача файлов")
    try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        startForeground(NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
      } else {
        startForeground(NOTIFICATION_ID, n)
      }
    } catch (e: Exception) {
      // Android 12+ refuses to start a foreground service from the background, Android 15 caps
      // dataSync time. The transfer still runs while the app is visible.
      stopSelf()
      return START_NOT_STICKY
    }
    acquireLocks()
    return START_NOT_STICKY
  }

  override fun onTimeout(startId: Int, fgsType: Int) {
    // Android 15: the daily dataSync budget ran out.
    stopSelf()
  }

  override fun onDestroy() {
    releaseLocks()
    super.onDestroy()
  }

  @Suppress("DEPRECATION")
  private fun acquireLocks() {
    if (wake == null) {
      val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
      wake = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "goget:transfer").apply {
        setReferenceCounted(false)
        // Safety net: never hold the CPU longer than 6 hours even if "stop" never arrives.
        acquire(6 * 60 * 60 * 1000L)
      }
    }
    if (wifi == null) {
      val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
      val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) WifiManager.WIFI_MODE_FULL_LOW_LATENCY else WifiManager.WIFI_MODE_FULL_HIGH_PERF
      wifi = wm.createWifiLock(mode, "goget:transfer").apply {
        setReferenceCounted(false)
        acquire()
      }
    }
  }

  private fun releaseLocks() {
    wake?.let { if (it.isHeld) it.release() }
    wake = null
    wifi?.let { if (it.isHeld) it.release() }
    wifi = null
  }

  private fun notification(text: String): Notification {
    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && nm.getNotificationChannel(CHANNEL) == null) {
      nm.createNotificationChannel(
        NotificationChannel(CHANNEL, "Передача файлов", NotificationManager.IMPORTANCE_LOW).apply {
          description = "Показывается, пока GoGet отправляет или принимает сборки"
          setShowBadge(false)
        }
      )
    }
    val open = PendingIntent.getActivity(
      this, 0,
      Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    )
    val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) Notification.Builder(this, CHANNEL) else @Suppress("DEPRECATION") Notification.Builder(this)
    return b.setContentTitle("GoGet")
      .setContentText(text)
      .setSmallIcon(android.R.drawable.stat_sys_download)
      .setOngoing(true)
      .setContentIntent(open)
      .build()
  }

  companion object {
    const val CHANNEL = "goget-transfers"
    const val NOTIFICATION_ID = 7301
    const val EXTRA_TEXT = "text"

    fun start(ctx: Context, text: String) {
      val i = Intent(ctx, TransferService::class.java).putExtra(EXTRA_TEXT, text)
      try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) ctx.startForegroundService(i) else ctx.startService(i)
      } catch (e: Exception) {
        // ForegroundServiceStartNotAllowedException: the app is in the background right now.
      }
    }

    fun stop(ctx: Context) {
      ctx.stopService(Intent(ctx, TransferService::class.java))
    }
  }
}

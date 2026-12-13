package com.rubymatrix.xionanything

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

// Keeps the app's process alive while the launcher installs or updates the game (gamefiles, the
// patcher: hours of downloading and unpacking, in the Rust side's own thread), with a notification
// that shows how far it has come. The work is not here: this service only holds the process in the
// foreground (Android stops a background app's work after a while), the CPU awake with the screen off,
// and Wi-Fi at full speed. android_game.rs drives it, through the static functions below.
class InstallService : Service() {
  private var wake: PowerManager.WakeLock? = null
  private var wifi: WifiManager.WifiLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val n = notification(this, intent?.getStringExtra(TITLE) ?: "Installing FINAL FANTASY XI", intent?.getStringExtra(TEXT) ?: "", -1f)
    if (Build.VERSION.SDK_INT >= 29) startForeground(ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    else startForeground(ID, n)
    if (wake == null) {
      wake = (getSystemService(POWER_SERVICE) as PowerManager)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "xi:install").apply { acquire(12 * 60 * 60 * 1000L) }
      @Suppress("DEPRECATION")
      wifi = (applicationContext.getSystemService(WIFI_SERVICE) as WifiManager)
        .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "xi:install").apply { acquire() }
    }
    // the system restarting it after it was stopped would start nothing: the install is gone with
    // the process, and the launcher offers to carry on from where it was
    return START_NOT_STICKY
  }

  // Android 15 gives a data sync service six hours a day; past it, the install goes on only while the
  // launcher is on screen
  override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()

  override fun onDestroy() {
    wake?.takeIf { it.isHeld }?.release()
    wifi?.takeIf { it.isHeld }?.release()
    super.onDestroy()
  }

  companion object {
    private const val ID = 1
    private const val CHANNEL = "install"
    private const val TITLE = "title"
    private const val TEXT = "text"

    private fun notification(context: Context, title: String, text: String, fraction: Float): Notification {
      val manager = context.getSystemService(NOTIFICATION_SERVICE) as NotificationManager
      if (manager.getNotificationChannel(CHANNEL) == null)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Installing the game", NotificationManager.IMPORTANCE_LOW))
      val open = PendingIntent.getActivity(
        context, 0,
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE,
      )
      return Notification.Builder(context, CHANNEL)
        .setSmallIcon(android.R.drawable.stat_sys_download)
        .setContentTitle(title)
        .setContentText(text)
        .setContentIntent(open)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .apply { if (fraction >= 0) setProgress(1000, (fraction * 1000).toInt(), false) else setProgress(0, 0, true) }
        .build()
    }

    /** The install begins: the service starts (the launcher is on screen: a tap started it). */
    @JvmStatic
    fun start(context: Context, title: String, text: String) {
      if (context is Activity && Build.VERSION.SDK_INT >= 33 &&
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
      ) context.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
      val intent = Intent(context, InstallService::class.java).putExtra(TITLE, title).putExtra(TEXT, text)
      context.startForegroundService(intent)
    }

    /** How far it has come: the notification only (fraction < 0: no measure yet). */
    @JvmStatic
    fun progress(context: Context, title: String, text: String, fraction: Float) {
      val manager = context.getSystemService(NOTIFICATION_SERVICE) as NotificationManager
      manager.notify(ID, notification(context, title, text, fraction))
    }

    /** Done, or stopped: the service, its locks and its notification go. */
    @JvmStatic
    fun stop(context: Context) {
      context.stopService(Intent(context, InstallService::class.java))
    }
  }
}

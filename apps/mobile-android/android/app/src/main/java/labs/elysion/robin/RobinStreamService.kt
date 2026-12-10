package labs.elysion.robin

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/**
 * Thin Kotlin foreground service shell for Robin Android:
 * - Keeps Rust audio engine alive while screen is off (mediaPlayback foreground service)
 * - Holds WIFI_MODE_FULL_LOW_LATENCY lock to minimize Wi-Fi jitter
 * - Holds PARTIAL_WAKE_LOCK during active streaming
 * - Listens to Wi-Fi network changes to wake Rust auto-reconnect immediately
 */
class RobinStreamService : Service() {

    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var connectivityManager: ConnectivityManager? = null

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            RobinNativeBridge.onNetworkAvailable()
        }
    }

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        startForeground(NOTIFICATION_ID, buildNotification("Robin is ready on LAN"))
        acquireLocks()
        registerNetworkCallback()
        RobinNativeBridge.initEngine(filesDir.absolutePath)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // START_STICKY lets Android recreate the service after process kill so Rust auto-resume kicks in.
        return START_STICKY
    }

    override fun onDestroy() {
        unregisterNetworkCallback()
        RobinNativeBridge.shutdownEngine()
        releaseLocks()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun acquireLocks() {
        val wifiMgr = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        val lockMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            WifiManager.WIFI_MODE_FULL_LOW_LATENCY
        } else {
            @Suppress("DEPRECATION")
            WifiManager.WIFI_MODE_FULL_HIGH_PERF
        }
        wifiLock = wifiMgr.createWifiLock(lockMode, "Robin:LowLatencyWifi").apply {
            setReferenceCounted(false)
            acquire()
        }

        val powerMgr = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = powerMgr.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Robin:AudioStream").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseLocks() {
        wifiLock?.takeIf { it.isHeld }?.release()
        wakeLock?.takeIf { it.isHeld }?.release()
    }

    private fun registerNetworkCallback() {
        val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        connectivityManager = cm
        val req = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .build()
        cm.registerNetworkCallback(req, networkCallback)
    }

    private fun unregisterNetworkCallback() {
        connectivityManager?.let {
            runCatching { it.unregisterNetworkCallback(networkCallback) }
        }
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Robin Audio Stream",
                NotificationManager.IMPORTANCE_LOW
            )
            getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        }
    }

    private fun buildNotification(statusText: String): Notification =
        NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("Robin")
            .setContentText(statusText)
            .setSmallIcon(android.R.drawable.ic_lock_silent_mode_off)
            .setOngoing(true)
            .build()

    companion object {
        private const val CHANNEL_ID = "robin_audio_stream"
        private const val NOTIFICATION_ID = 48120
    }
}

object RobinNativeBridge {
    init {
        System.loadLibrary("robin_mobile_android")
    }

    external fun initEngine(configDir: String)
    external fun onNetworkAvailable()
    external fun shutdownEngine()
}

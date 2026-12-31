package io.github.ninjakasav.kokum.trial;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;

/** Tells Rust whether the network's data is dear. */
class Network extends ConnectivityManager.NetworkCallback {
    static {
        System.loadLibrary("kokum_android");
    }

    private static Network watching;

    /** Until the process ends. Call it on the main thread. */
    static void watch(Context app) {
        if (watching == null) {
            watching = new Network();
            app.getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(watching);
        }
    }

    @Override
    public void onCapabilitiesChanged(android.net.Network network, NetworkCapabilities can) {
        changed(!can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED));
    }

    private static native void changed(boolean metered);
}

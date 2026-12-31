package io.github.ninjakasav.kokum.trial;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;

/** Tells Rust whether there is a network, and whether its data is dear. */
class Network extends ConnectivityManager.NetworkCallback {
    static {
        System.loadLibrary("kokum_android");
    }

    private static Network watching;

    /** Until the process ends. Call it on the main thread. */
    static void watch(Context app) {
        if (watching == null) {
            watching = new Network();
            ConnectivityManager networks = app.getSystemService(ConnectivityManager.class);
            if (networks.getActiveNetwork() != null) {
                // The first news may come too late for the first track.
                changed(networks.isActiveNetworkMetered());
            }
            networks.registerDefaultNetworkCallback(watching);
        }
    }

    @Override
    public void onCapabilitiesChanged(android.net.Network network, NetworkCapabilities can) {
        changed(!can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED));
    }

    @Override
    public void onLost(android.net.Network network) {
        lost();
    }

    private static native void changed(boolean metered);

    private static native void lost();
}

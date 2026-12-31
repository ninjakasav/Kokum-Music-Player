package io.github.ninjakasav.kokum.trial;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import android.util.Log;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.InvalidKeyException;
import java.security.KeyStore;
import java.security.UnrecoverableKeyException;
import java.util.Arrays;

import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Encrypts passwords with a key that never leaves Android's keystore. Called from Rust, on any thread. */
final class Secrets {
    private static final String STORE = "AndroidKeyStore";
    private static final String KEY = "passwords";
    private static final String CIPHER = "AES/GCM/NoPadding";
    private static final int IV_BYTES = 12;
    private static final int TAG_BITS = 128;

    private Secrets() {}

    /** The result only opens under the same name. */
    static synchronized String lock(String name, String secret) throws GeneralSecurityException, IOException {
        Cipher cipher = Cipher.getInstance(CIPHER);
        try {
            SecretKey key = key();
            cipher.init(Cipher.ENCRYPT_MODE, key != null ? key : newKey());
        } catch (InvalidKeyException | UnrecoverableKeyException e) {
            // What it has locked is lost anyway.
            Log.w("kokum", "a new key for the passwords: " + e);
            cipher.init(Cipher.ENCRYPT_MODE, newKey());
        }
        cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
        byte[] locked = cipher.doFinal(secret.getBytes(StandardCharsets.UTF_8));
        byte[] iv = cipher.getIV();
        byte[] all = Arrays.copyOf(iv, iv.length + locked.length);
        System.arraycopy(locked, 0, all, iv.length, locked.length);
        return Base64.encodeToString(all, Base64.NO_WRAP);
    }

    /** Null if nobody can open it any more, such as without its key. */
    static synchronized String open(String name, String locked) throws GeneralSecurityException, IOException {
        try {
            byte[] all = Base64.decode(locked, Base64.NO_WRAP);
            SecretKey key = key();
            if (key == null || all.length <= IV_BYTES) {
                return null;
            }
            Cipher cipher = Cipher.getInstance(CIPHER);
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(TAG_BITS, all, 0, IV_BYTES));
            cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
            byte[] secret = cipher.doFinal(all, IV_BYTES, all.length - IV_BYTES);
            return new String(secret, StandardCharsets.UTF_8);
        } catch (AEADBadTagException | InvalidKeyException | UnrecoverableKeyException
                | IllegalArgumentException e) {
            Log.w("kokum", "a password can't be read any more: " + e);
            return null;
        }
    }

    private static SecretKey key() throws GeneralSecurityException, IOException {
        KeyStore store = KeyStore.getInstance(STORE);
        store.load(null);
        return (SecretKey) store.getKey(KEY, null);
    }

    private static SecretKey newKey() throws GeneralSecurityException {
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE);
        generator.init(new KeyGenParameterSpec.Builder(
                KEY, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }
}

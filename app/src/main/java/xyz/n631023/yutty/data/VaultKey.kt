package xyz.n631023.yutty.data

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The replica's 32-byte data key, wrapped by a non-exportable Android
 * Keystore key and kept in no-backup storage, plus the install marker the
 * replica uses to notice it was copied to another installation.
 *
 * File I/O and Keystore calls: use off the main thread.
 */
object VaultKey {
    private const val ALIAS = "yutty-vault-wrap"
    private const val KEY_FILE = "vault.key"
    private const val INSTALL_FILE = "install-id"
    private const val TAG_BITS = 128

    fun installId(context: Context): String {
        val f = File(context.noBackupFilesDir, INSTALL_FILE)
        if (f.exists()) return f.readText().trim()
        val id = UUID.randomUUID().toString()
        writeAtomic(f, id.toByteArray())
        return id
    }

    /** Returns the data key, creating and wrapping a new one on first use. */
    fun dataKey(context: Context): ByteArray {
        val f = File(context.noBackupFilesDir, KEY_FILE)
        val wrap = wrappingKey()
        if (f.exists()) {
            val blob = f.readBytes()
            val iv = blob.copyOfRange(0, 12)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, wrap, GCMParameterSpec(TAG_BITS, iv))
            return cipher.doFinal(blob, 12, blob.size - 12)
        }
        val key = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, wrap)
        writeAtomic(f, cipher.iv + cipher.doFinal(key))
        return key
    }

    private fun wrappingKey(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    private fun writeAtomic(target: File, bytes: ByteArray) {
        val tmp = File(target.parentFile, target.name + ".tmp")
        tmp.outputStream().use {
            it.write(bytes)
            it.fd.sync()
        }
        if (!tmp.renameTo(target)) error("could not write ${target.name}")
    }
}

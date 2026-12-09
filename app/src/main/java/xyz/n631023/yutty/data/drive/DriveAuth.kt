package xyz.n631023.yutty.data.drive

import android.accounts.Account
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.ApiException
import com.google.android.gms.common.api.CommonStatusCodes
import com.google.android.gms.common.api.Scope
import kotlinx.coroutines.tasks.await

/**
 * Access tokens for Drive's `appDataFolder`, from Play services. There is
 * no client secret and no refresh token in the app: Google recognizes the
 * app by its package name and signing certificate, registered as an Android
 * client in the same Cloud project as the desktop (whose `appDataFolder`
 * this is), and hands out short-lived tokens for scopes the user granted.
 */
class DriveAuth(private val context: Context) {
    /** Google needs the user (pick an account, grant access): launch [intent]. */
    class NeedsUser(val intent: PendingIntent) : Exception("Google needs you to sign in")

    private fun request(account: String?) = AuthorizationRequest.builder()
        .setRequestedScopes(SCOPES)
        .apply { if (account != null) setAccount(Account(account, "com.google")) }
        .build()

    /**
     * A token for [account] (`null`: let the user pick). Throws [NeedsUser]
     * when Google has to ask; from the background that ends the sync with a
     * credentials error.
     */
    suspend fun token(account: String?): String {
        val result = Identity.getAuthorizationClient(context).authorize(request(account)).await()
        return tokenOf(result)
    }

    /**
     * The token from the activity result of a [NeedsUser] intent. Throws
     * [Cancelled] when the user backed out, [Failed] with Google's status
     * otherwise.
     */
    fun tokenFrom(data: Intent?): String {
        val r = try {
            Identity.getAuthorizationClient(context).getAuthorizationResultFromIntent(data)
        } catch (e: ApiException) {
            if (e.statusCode == CommonStatusCodes.CANCELED) throw Cancelled()
            throw Failed(e.statusCode)
        }
        return tokenOf(r)
    }

    class Cancelled : Exception("cancelled")

    /** Google refused; [code] is a `CommonStatusCodes` value (10 = DEVELOPER_ERROR: client not registered for this signature). */
    class Failed(val code: Int) : Exception("${CommonStatusCodes.getStatusCodeString(code)} ($code)")

    /** Drops a token Drive rejected, so the next [token] is fresh. */
    suspend fun forget(token: String) {
        runCatching {
            Identity.getAuthorizationClient(context).clearToken(ClearTokenRequest.builder().setToken(token).build()).await()
        }
    }

    private fun tokenOf(r: AuthorizationResult): String {
        r.pendingIntent?.takeIf { r.hasResolution() }?.let { throw NeedsUser(it) }
        if (!r.grantedScopes.contains(DRIVE_APPDATA)) throw SecurityException("Drive access was not granted")
        return r.accessToken ?: throw SecurityException("Google returned no access token")
    }

    companion object {
        const val DRIVE_APPDATA = "https://www.googleapis.com/auth/drive.appdata"
        private val SCOPES = listOf(Scope(DRIVE_APPDATA), Scope("https://www.googleapis.com/auth/userinfo.email"))
    }
}

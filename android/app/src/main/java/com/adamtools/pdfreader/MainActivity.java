package com.adamtools.pdfreader;

import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.UriPermission;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import android.print.PageRange;
import android.print.PrintAttributes;
import android.print.PrintDocumentAdapter;
import android.print.PrintDocumentInfo;
import android.print.PrintManager;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.speech.tts.Voice;
import android.text.InputType;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.Toast;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Set;

/**
 * Lo mínimo que hay que hacer del lado de Java: elegir archivos, recibir "Abrir con…",
 * portapapeles y diálogos de texto. Todo lo demás está en Rust (src/platform/android.rs),
 * que busca estos métodos por nombre: si se renombran acá, hay que cambiarlos allá.
 */
public class MainActivity extends NativeActivity {
    static {
        // NativeActivity también la carga, pero sin esto Java no encuentra los métodos nativos.
        System.loadLibrary("adam_pdf_reader");
    }

    private static final int REQUEST_PICK = 1;
    private static final int REQUEST_SAVE = 2;
    private static final int REQUEST_IMAGE = 3;
    private static final int REQUEST_INSERT = 4;
    private static final int REQUEST_FOLDER = 5;
    private static final int REQUEST_CERTIFICATE = 6;

    // Mismos valores que TextPurpose en src/platform/mod.rs.
    private static final int PURPOSE_PASSWORD = 1;
    private static final int PURPOSE_PAGE = 2;
    private static final int PURPOSE_NOTE = 3;
    private static final int PURPOSE_LONG_FIELD = 5;
    private static final int PURPOSE_NEW_PASSWORD = 8;
    private static final int PURPOSE_CERTIFICATE_PASSWORD = 11;

    private static native void nativeOpenFile(String path, String name, String location);
    private static native void nativeImage(String path);
    private static native void nativeInsertFile(String path, String name);
    private static native void nativeCertificate(String path, String name);
    private static native void nativeText(int purpose, String value);
    private static native void nativeBack();
    private static native void nativeSaved();
    private static native void nativeError(String message);
    private static native void nativeSpoken(int token);
    private static native void nativeSpeechError(String message);
    private static native void nativeVoices(String list);
    private static native void nativeInsets(int left, int top, int right, int bottom);

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        }
        if (Build.VERSION.SDK_INT >= 28) {
            WindowManager.LayoutParams params = getWindow().getAttributes();
            params.layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(params);
        }
        View decor = getWindow().getDecorView();
        decor.setOnApplyWindowInsetsListener((view, insets) -> {
            reportInsets(insets);
            return view.onApplyWindowInsets(insets);
        });
        if (Build.VERSION.SDK_INT >= 33) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, MainActivity::nativeBack);
        }
        if (savedInstanceState == null) {
            handleIntent(getIntent());
        }
    }

    @SuppressWarnings("deprecation")
    private static void reportInsets(WindowInsets insets) {
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets i = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            nativeInsets(i.left, i.top, i.right, i.bottom);
        } else {
            nativeInsets(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
        }
    }

    /**
     * La parte en Rust no se entera de que la ventana se cierra, y super.onDestroy() la
     * esperaría para siempre: la siguiente apertura quedaría con la pantalla en blanco.
     * Por eso acá se termina el proceso, y la próxima vez arranca de cero.
     */
    @Override
    protected void onDestroy() {
        android.os.Process.killProcess(android.os.Process.myPid());
        super.onDestroy();
    }

    /** Volver en Android 12 y anteriores, si la parte en Rust no recibió la tecla. */
    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        nativeBack();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    private void handleIntent(Intent intent) {
        if (intent != null && Intent.ACTION_VIEW.equals(intent.getAction())
                && intent.getData() != null) {
            importFile(intent.getData());
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQUEST_PICK && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            importFile(data.getData());
        }
        if (requestCode == REQUEST_INSERT && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            importInsert(data.getData());
        }
        if (requestCode == REQUEST_FOLDER && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            exportFiles(data.getData());
        }
        if (requestCode == REQUEST_CERTIFICATE && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            importCertificate(data.getData());
        }
        if (requestCode == REQUEST_IMAGE && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            importImage(data.getData());
        }
        if (requestCode == REQUEST_SAVE && resultCode == RESULT_OK
                && data != null && data.getData() != null) {
            exportFile(data.getData());
        }
    }

    private File pendingSave() {
        return new File(getFilesDir(), "para-guardar.pdf");
    }

    /** Copia el PDF que preparó Rust al lugar que eligió el usuario. */
    private void exportFile(Uri uri) {
        new Thread(() -> {
            File source = pendingSave();
            // "wt": si ya existía un archivo más largo, que no queden restos.
            try (InputStream in = new FileInputStream(source);
                 OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) {
                    throw new IOException("el destino no respondió");
                }
                copy(in, out);
            } catch (IOException | RuntimeException e) {
                nativeError("No se pudo guardar: " + e.getMessage());
                return;
            }
            source.delete();
            nativeSaved();
        }).start();
    }

    private static void copy(InputStream in, OutputStream out) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        int n;
        while ((n = in.read(buffer)) > 0) {
            out.write(buffer, 0, n);
        }
    }

    /** Copia el documento a la caché privada, porque Rust necesita un archivo común. */
    private void importFile(Uri uri) {
        // Solo contenido compartido por otra aplicación; nunca rutas "file:" sueltas,
        // que podrían apuntar a archivos privados de esta misma aplicación.
        if (!"content".equals(uri.getScheme())) {
            nativeError("No se puede abrir ese tipo de dirección.");
            return;
        }
        new Thread(() -> {
            try {
                String name = displayName(uri);
                File target = File.createTempFile("documento", ".pdf", getCacheDir());
                try (InputStream in = getContentResolver().openInputStream(uri);
                     OutputStream out = new FileOutputStream(target)) {
                    if (in == null) {
                        throw new IOException("el origen no respondió");
                    }
                    copy(in, out);
                }
                nativeOpenFile(target.getAbsolutePath(), name, keepAccess(uri));
            } catch (IOException | RuntimeException e) {
                nativeError("No se pudo leer el documento: " + e.getMessage());
            }
        }).start();
    }

    /** Copia un PDF cuyas páginas se van a agregar al que está abierto. */
    private void importInsert(Uri uri) {
        new Thread(() -> {
            try {
                String name = displayName(uri);
                File target = File.createTempFile("agregar", ".pdf", getCacheDir());
                try (InputStream in = getContentResolver().openInputStream(uri);
                     OutputStream out = new FileOutputStream(target)) {
                    if (in == null) {
                        throw new IOException("el origen no respondió");
                    }
                    copy(in, out);
                }
                nativeInsertFile(target.getAbsolutePath(), name);
            } catch (IOException | RuntimeException e) {
                nativeError("No se pudo leer el documento: " + e.getMessage());
            }
        }).start();
    }

    /** Copia el certificado para firmar. Rust borra la copia apenas la lee. */
    private void importCertificate(Uri uri) {
        new Thread(() -> {
            File target = new File(getCacheDir(), "certificado");
            try (InputStream in = getContentResolver().openInputStream(uri);
                 OutputStream out = new FileOutputStream(target)) {
                if (in == null) {
                    throw new IOException("el origen no respondió");
                }
                copy(in, out);
            } catch (IOException | RuntimeException e) {
                target.delete();
                nativeError("No se pudo leer el certificado: " + e.getMessage());
                return;
            }
            nativeCertificate(target.getAbsolutePath(), displayName(uri));
        }).start();
    }

    /** Archivos que hizo Rust, a la espera de que el usuario elija la carpeta. */
    private File exportFolder;

    /** Copia los archivos preparados a la carpeta que eligió el usuario. */
    private void exportFiles(Uri tree) {
        File folder = exportFolder;
        new Thread(() -> {
            File[] files = folder == null ? null : folder.listFiles();
            if (files == null) {
                nativeError("No se encontraron los archivos para guardar.");
                return;
            }
            Arrays.sort(files);
            Uri parent = DocumentsContract.buildDocumentUriUsingTree(
                    tree, DocumentsContract.getTreeDocumentId(tree));
            try {
                for (File file : files) {
                    Uri target = DocumentsContract.createDocument(
                            getContentResolver(), parent, mimeType(file.getName()),
                            file.getName());
                    if (target == null) {
                        throw new IOException("la carpeta no admite archivos nuevos");
                    }
                    try (InputStream in = new FileInputStream(file);
                         OutputStream out = getContentResolver().openOutputStream(target)) {
                        if (out == null) {
                            throw new IOException("el destino no respondió");
                        }
                        copy(in, out);
                    }
                    file.delete();
                }
            } catch (IOException | RuntimeException e) {
                nativeError("No se pudo guardar: " + e.getMessage());
                return;
            }
            nativeSaved();
        }).start();
    }

    private static String mimeType(String name) {
        if (name.endsWith(".png")) {
            return "image/png";
        } else if (name.endsWith(".jpg")) {
            return "image/jpeg";
        } else if (name.endsWith(".txt")) {
            return "text/plain";
        }
        return "application/pdf";
    }

    /** Copia la imagen elegida para la firma. Siempre al mismo lugar: se usa enseguida. */
    private void importImage(Uri uri) {
        new Thread(() -> {
            File target = new File(getCacheDir(), "imagen-firma");
            try (InputStream in = getContentResolver().openInputStream(uri);
                 OutputStream out = new FileOutputStream(target)) {
                if (in == null) {
                    throw new IOException("el origen no respondió");
                }
                copy(in, out);
            } catch (IOException | RuntimeException e) {
                nativeError("No se pudo leer la imagen: " + e.getMessage());
                return;
            }
            nativeImage(target.getAbsolutePath());
        }).start();
    }

    /**
     * Pide conservar el permiso de lectura para poder reabrirlo otro día desde "Recientes".
     * Devuelve la dirección, o "" si no se puede (suele pasar con lo que envían otras
     * aplicaciones).
     */
    private String keepAccess(Uri uri) {
        try {
            getContentResolver().takePersistableUriPermission(
                    uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            return uri.toString();
        } catch (SecurityException e) {
            for (UriPermission kept : getContentResolver().getPersistedUriPermissions()) {
                if (kept.isReadPermission() && kept.getUri().equals(uri)) {
                    return uri.toString();
                }
            }
            return "";
        }
    }

    private String displayName(Uri uri) {
        String[] columns = {OpenableColumns.DISPLAY_NAME};
        try (Cursor cursor = getContentResolver().query(uri, columns, null, null, null)) {
            if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
                return cursor.getString(0);
            }
        } catch (RuntimeException e) {
            // Hay proveedores que no informan el nombre; no es motivo para fallar.
        }
        return "documento.pdf";
    }

    // --- Métodos que llama Rust ------------------------------------------------------

    public void pickFile() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("application/pdf");
            try {
                startActivityForResult(intent, REQUEST_PICK);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no tiene un selector de archivos.");
            }
        });
    }

    /** Elige un PDF para agregar sus páginas al que está abierto. */
    public void pickInsert() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("application/pdf");
            try {
                startActivityForResult(intent, REQUEST_INSERT);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no tiene un selector de archivos.");
            }
        });
    }

    /** Pregunta en qué carpeta guardar los archivos que preparó Rust. */
    public void saveFiles(String folder) {
        runOnUiThread(() -> {
            exportFolder = new File(folder);
            try {
                startActivityForResult(
                        new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), REQUEST_FOLDER);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no permite elegir dónde guardar.");
            }
        });
    }

    /** Elige una imagen para la firma. */
    public void pickImage() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("image/*");
            intent.putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"image/png", "image/jpeg"});
            try {
                startActivityForResult(intent, REQUEST_IMAGE);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no tiene un selector de archivos.");
            }
        });
    }

    /** Elige un certificado .p12 o .pfx. Hay aplicaciones que no saben de qué tipo es. */
    public void pickCertificate() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            try {
                startActivityForResult(intent, REQUEST_CERTIFICATE);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no tiene un selector de archivos.");
            }
        });
    }

    /** Vuelve a abrir un documento de la lista de recientes. */
    public void reopenFile(String location) {
        runOnUiThread(() -> importFile(Uri.parse(location)));
    }

    /** `path` es siempre pendingSave(); se recibe para que quede claro en Rust. */
    public void saveFile(String path, String name) {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType(mimeType(name));
            intent.putExtra(Intent.EXTRA_TITLE, name);
            try {
                startActivityForResult(intent, REQUEST_SAVE);
            } catch (ActivityNotFoundException e) {
                nativeError("Este dispositivo no permite elegir dónde guardar.");
            }
        });
    }

    /** Abre el diálogo de impresión de Android con un PDF ya preparado por Rust. */
    public void printFile(String path, String name) {
        runOnUiThread(() -> {
            PrintManager manager = (PrintManager) getSystemService(PRINT_SERVICE);
            if (manager == null) {
                nativeError("Este dispositivo no puede imprimir.");
                return;
            }
            manager.print(name, new PdfPrintAdapter(new File(path), name), null);
        });
    }

    /** Entrega el archivo tal cual: ya es un PDF, y Android se ocupa de elegir páginas. */
    private static class PdfPrintAdapter extends PrintDocumentAdapter {
        private final File file;
        private final String name;

        PdfPrintAdapter(File file, String name) {
            this.file = file;
            this.name = name;
        }

        @Override
        public void onLayout(PrintAttributes before, PrintAttributes now,
                CancellationSignal cancel, LayoutResultCallback callback, Bundle extras) {
            if (cancel.isCanceled()) {
                callback.onLayoutCancelled();
                return;
            }
            PrintDocumentInfo info = new PrintDocumentInfo.Builder(name)
                    .setContentType(PrintDocumentInfo.CONTENT_TYPE_DOCUMENT)
                    .build();
            callback.onLayoutFinished(info, !now.equals(before));
        }

        @Override
        public void onWrite(PageRange[] pages, ParcelFileDescriptor target,
                CancellationSignal cancel, WriteResultCallback callback) {
            new Thread(() -> {
                try (InputStream in = new FileInputStream(file);
                     OutputStream out = new FileOutputStream(target.getFileDescriptor())) {
                    copy(in, out);
                } catch (IOException e) {
                    callback.onWriteFailed(e.getMessage());
                    return;
                }
                callback.onWriteFinished(new PageRange[] {PageRange.ALL_PAGES});
            }).start();
        }

        @Override
        public void onFinish() {
            file.delete();
        }
    }

    @SuppressWarnings("deprecation")
    public void setImmersive(boolean on) {
        runOnUiThread(() -> {
            // Durante una presentación la pantalla no se debe apagar.
            if (on) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
            if (Build.VERSION.SDK_INT >= 30) {
                WindowInsetsController controller = getWindow().getInsetsController();
                if (controller == null) {
                    return;
                }
                controller.setSystemBarsBehavior(
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                if (on) {
                    controller.hide(WindowInsets.Type.systemBars());
                } else {
                    controller.show(WindowInsets.Type.systemBars());
                }
            } else {
                getWindow().getDecorView().setSystemUiVisibility(on
                        ? View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        : View.SYSTEM_UI_FLAG_VISIBLE);
            }
        });
    }

    // --- Voz ---

    private TextToSpeech speech;

    /** Prepara el motor de voz, que tarda un momento, e informa qué voces tiene. */
    public void findVoices() {
        runOnUiThread(() -> {
            if (speech != null) {
                reportVoices();
                return;
            }
            speech = new TextToSpeech(this, status -> runOnUiThread(() -> {
                if (status != TextToSpeech.SUCCESS) {
                    speech = null;
                    nativeVoices("");
                    return;
                }
                speech.setOnUtteranceProgressListener(new UtteranceProgressListener() {
                    @Override
                    public void onStart(String id) {
                    }

                    @Override
                    public void onDone(String id) {
                        nativeSpoken(Integer.parseInt(id));
                    }

                    @Override
                    @SuppressWarnings("deprecation")
                    public void onError(String id) {
                        nativeSpeechError("El motor de voz del teléfono dio un error.");
                    }
                });
                reportVoices();
            }));
        });
    }

    private void reportVoices() {
        List<String> lines = new ArrayList<>();
        Set<Voice> voices = null;
        try {
            voices = speech.getVoices();
        } catch (RuntimeException e) {
            // Hay motores que fallan al listarlas, pero igual hablan.
        }
        if (voices != null) {
            for (Voice voice : voices) {
                // Las que usan internet mandarían el texto del documento a otra empresa.
                if (!voice.isNetworkConnectionRequired() && !voice.getFeatures().contains(
                        TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED)) {
                    String language = voice.getLocale().toLanguageTag();
                    lines.add(voice.getName() + "\t" + voice.getLocale().getDisplayName()
                            + " (" + voice.getName() + ")\t" + language);
                }
            }
        }
        java.util.Collections.sort(lines);
        if (lines.isEmpty()) {
            lines.add("\tVoz del teléfono\t"
                    + java.util.Locale.getDefault().toLanguageTag());
        }
        nativeVoices(String.join("\n", lines));
    }

    public void speak(int token, String text, String name, float rate) {
        runOnUiThread(() -> {
            if (speech == null) {
                nativeSpeechError("El motor de voz no está listo.");
                return;
            }
            // Con la pantalla apagada Android frena la aplicación y se cortaría.
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            Voice current = speech.getVoice();
            if (!name.isEmpty() && (current == null || !name.equals(current.getName()))) {
                for (Voice voice : speech.getVoices()) {
                    if (voice.getName().equals(name)) {
                        speech.setVoice(voice);
                    }
                }
            }
            speech.setSpeechRate(rate);
            int result = speech.speak(
                    text, TextToSpeech.QUEUE_FLUSH, null, String.valueOf(token));
            if (result != TextToSpeech.SUCCESS) {
                nativeSpeechError("El motor de voz del teléfono no respondió.");
            }
        });
    }

    public void stopSpeaking() {
        runOnUiThread(() -> {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            if (speech != null) {
                speech.stop();
            }
        });
    }

    public void sendToBackground() {
        runOnUiThread(() -> moveTaskToBack(true));
    }

    public void copyText(String text) {
        runOnUiThread(() -> {
            ClipboardManager clipboard = getSystemService(ClipboardManager.class);
            clipboard.setPrimaryClip(ClipData.newPlainText("AdamPDFreader", text));
            // Desde Android 13 el propio sistema avisa que se copió.
            if (Build.VERSION.SDK_INT < 33) {
                Toast.makeText(this, "Texto copiado", Toast.LENGTH_SHORT).show();
            }
        });
    }

    public void askText(int purpose, String title, String initial) {
        runOnUiThread(() -> {
            if (isFinishing()) {
                return;
            }
            EditText input = new EditText(this);
            boolean multiline = purpose == PURPOSE_NOTE || purpose == PURPOSE_LONG_FIELD;
            if (!multiline) {
                input.setSingleLine(true);
            }
            input.setText(initial);
            if (multiline) {
                input.setInputType(InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                        | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
                input.setMinLines(3);
                input.setMaxLines(8);
                input.setSelection(input.length());
            } else {
                input.selectAll();
                input.setImeOptions(EditorInfo.IME_ACTION_DONE);
            }
            if (purpose == PURPOSE_PASSWORD || (purpose >= PURPOSE_NEW_PASSWORD
                    && purpose <= PURPOSE_CERTIFICATE_PASSWORD)) {
                input.setInputType(InputType.TYPE_CLASS_TEXT
                        | InputType.TYPE_TEXT_VARIATION_PASSWORD);
            } else if (purpose == PURPOSE_PAGE) {
                input.setInputType(InputType.TYPE_CLASS_NUMBER);
            }
            int margin = Math.round(20 * getResources().getDisplayMetrics().density);
            FrameLayout frame = new FrameLayout(this);
            frame.setPadding(margin, margin / 2, margin, 0);
            frame.addView(input);

            AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(frame)
                    .setPositiveButton("Aceptar",
                            (d, w) -> nativeText(purpose, input.getText().toString()))
                    .setNegativeButton("Cancelar", null)
                    .create();
            if (!multiline) {
                input.setOnEditorActionListener((view, action, event) -> {
                    nativeText(purpose, input.getText().toString());
                    dialog.dismiss();
                    return true;
                });
            }
            if (dialog.getWindow() != null) {
                dialog.getWindow().setSoftInputMode(
                        WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
            }
            dialog.show();
            input.requestFocus();
        });
    }
}

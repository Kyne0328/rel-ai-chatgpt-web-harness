using System;
using System.Drawing;
using System.IO;
using System.Text;
using System.Windows.Forms;

// Disposable Windows CI-owned app. It never launches a shell, opens the
// browser, touches other windows, or reads arbitrary files.
internal static class RelaiNativeEffectsFixture
{
    [STAThread]
    private static void Main(string[] args)
    {
        if (args.Length != 3) return;
        string ready = args[0], trigger = args[1], state = args[2];
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        Form form = new Form();
        form.Text = "RelAI owned native effect fixture";
        form.Name = "RelaiNativeOwnedWindow";
        form.StartPosition = FormStartPosition.Manual;
        form.Location = new Point(80, 120);
        form.ClientSize = new Size(420, 260);
        form.FormBorderStyle = FormBorderStyle.FixedSingle;
        form.MaximizeBox = false;
        form.TopMost = true;
        form.BackColor = Color.FromArgb(220, 30, 40);

        TextBox editor = new TextBox();
        editor.Name = "NativeEffectEditor";
        editor.AccessibleName = "NativeEffectEditor";
        editor.Location = new Point(24, 30);
        editor.Size = new Size(350, 35);
        editor.Text = "Initial native fixture";

        Button button = new Button();
        button.Name = "NativeEffectButton";
        button.AccessibleName = "NativeEffectButton";
        button.Text = "NativeEffectButton";
        button.Location = new Point(24, 105);
        button.Size = new Size(175, 40);

        Label label = new Label();
        label.Name = "NativeEffectChange";
        label.AccessibleName = "NativeEffectChange";
        label.Text = "Stable native fixture";
        label.Location = new Point(24, 165);
        label.AutoSize = false;
        label.Size = new Size(350, 30);
        label.BackColor = Color.White;

        Panel marker = new Panel();
        marker.Location = new Point(350, 190);
        marker.Size = new Size(55, 55);
        marker.BackColor = Color.FromArgb(25, 40, 220);

        form.Controls.Add(editor);
        form.Controls.Add(button);
        form.Controls.Add(label);
        form.Controls.Add(marker);

        int clicks = 0;
        int changes = 0;
        button.Click += delegate { clicks++; };
        System.Windows.Forms.Timer heartbeat = new System.Windows.Forms.Timer();
        heartbeat.Interval = 100;
        heartbeat.Tick += delegate
        {
            try
            {
                if (File.Exists(trigger))
                {
                    File.Delete(trigger);
                    changes++;
                    label.Text = "Changed " + changes.ToString();
                    label.BackColor = Color.FromArgb(220, 210, 20);
                    label.Invalidate();
                    form.Invalidate();
                }
                // Only synthetic data from our own managed window.
                string snapshot = clicks.ToString() + "\n"
                    + changes.ToString() + "\n" + editor.Text + "\n";
                File.WriteAllText(state, snapshot, Encoding.UTF8);
            }
            catch (IOException) { /* a concurrent fixture reader; next tick updates */ }
        };
        form.Shown += delegate
        {
            form.Activate();
            editor.Focus();
            File.WriteAllText(ready, form.Handle.ToInt64().ToString(), Encoding.UTF8);
            heartbeat.Start();
        };
        form.FormClosed += delegate { heartbeat.Stop(); heartbeat.Dispose(); };
        Application.Run(form);
    }
}

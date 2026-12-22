# Lab Manager

A window for the virtual machines on your computer: start, stop, freeze and connect to them, see
live previews, and check what each one costs in CPU, memory and disk.

## First use

1. Install it from Axentra Command. The first install also brings in the virtualization software
   (KVM, libvirt and Virtual Machine Manager), so it's the biggest download of the set.
2. Sign out and back in once, so your account can manage virtual machines. If Lab Manager still
   says permission denied, run `sudo usermod -aG libvirt $USER`, then sign out and back in.
3. Create a machine in **Virtual Machine Manager**. It shows up in Lab Manager by itself.

Your computer needs hardware virtualization turned on in its BIOS/UEFI (Intel VT-x or AMD-V).

## Want a lab to practise on?

Microsoft offers a free, pre-built Windows network with a domain controller, servers and Windows 11
PCs. Press the **i** button in Lab Manager, or see [LAB-KIT.md](LAB-KIT.md).

## Good to know

- **Start all** starts machines one after another and skips any there isn't enough free RAM for.
- **Freeze all** saves every running machine to disk and frees its memory. **Resume all** brings
  them back where they left off.
- Windows details, such as its version and who is signed in, need the QEMU guest agent in the VM.

## Optional: your own notes and start order

In `~/.config/lab-manager/settings.json`:

```json
{
  "plan": { "dc1": ["server", "Domain controller", "10.0.0.6"] },
  "start_order": ["dc1"],
  "wait_for": ["dc1"]
}
```

`wait_for` lists VMs that must answer before **Start all** goes on. They need the QEMU guest agent.

## Optional: share a folder with a Windows VM

This needs one permission rule, because the VM isn't allowed to open files in your home folder:

```bash
mkdir -p ~/.local/share/lab-manager/share
echo "$HOME/.local/share/lab-manager/share/*.sock rw," | sudo tee -a /etc/apparmor.d/local/abstractions/libvirt-qemu
```

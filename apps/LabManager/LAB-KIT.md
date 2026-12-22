# A ready-made Windows lab

Microsoft's free **Windows 11 and Office 365 Deployment Lab Kit** is a small, pre-built company network. It has a domain controller, an internet gateway, a Configuration Manager server and Windows 11 PCs, plus step-by-step lab guides.

It's made for practising Windows deployment, but it's a complete domain. You can also use it to learn Active Directory, Group Policy, DNS and DHCP, PowerShell or troubleshooting.

**Get it here:** https://info.microsoft.com/ww-landing-windows-11-office-365-lab-kit.html

Microsoft asks for your name, email, company and phone number before the download. The Windows software in it is a time-limited evaluation.

## What you need

- **A Windows PC with Hyper-V, once.** The kit builds Hyper-V machines, so its own setup has to run there. The same computer started in Windows is fine.
- **This Zorin computer:** hardware virtualization turned on and about 280 GB of free disk space, plus up to about 100 GB while converting.
- **Memory:** the three servers use 18 GB together, and each Windows 11 PC 4 GB more. 32 GB is comfortable.

## 1. On Windows

1. Run the kit's setup, following its Setup Guide, and wait until every VM is built.
2. Shut down every VM in Hyper-V. Don't save or pause them.
3. Copy the whole lab folder to an external drive, or leave it where it is if this is the same computer.
4. Shut Windows down fully: hold **Shift** while you choose **Shut down**.

## 2. On this computer

Open **Lab Manager**, press the **i** button at the top, then **Set up from a folder…** and choose the lab folder. Or use a terminal. This looks without changing anything:

```bash
axentra-lab-kit plan "/media/$USER/DRIVE/LAB FOLDER"
```

This does it:

```bash
axentra-lab-kit setup "/media/$USER/DRIVE/LAB FOLDER"
```

It shows the plan and asks before it starts. Then it:

- merges each VM's Hyper-V checkpoints into one disk. Your lab folder is only read
- creates two networks: one private to the lab, and one that reaches the internet through this computer
- creates the VMs, and builds a small setup CD for them

If it stops partway, run it again and it continues. VMs you already have are never changed. To keep the lab on another drive, add `--lab /path/to/folder`.

## 3. First start, once

1. In Lab Manager, start **HYD-DC1**, **HYD-GW1** and **HYD-CM1**, and wait for their sign-in screens.
2. Open **HYD-DC1** and sign in as `CORP\LabAdmin`. The password is in the kit's Setup Guide.
3. Open PowerShell as administrator and run:

   ```powershell
   powershell -ExecutionPolicy Bypass -File D:\lab-setup.ps1
   ```

   On all three servers it installs the guest tools, puts the lab's fixed network addresses back, renews the Windows evaluation period (this only works a limited number of times) and restarts.
4. About ten minutes later, on this computer:

   ```bash
   axentra-lab-kit finish
   ```

   This makes Shut down work properly from Lab Manager, keeps the VMs' screens on, and installs the guest tools on the Windows 11 PCs as they start. Add `--pause-updates` to also stop automatic Windows updates in the lab.

From then on, **Start all** starts the domain controller first and waits for it, then the gateway, then the rest.

## If something goes wrong

| What you see | What to do |
|---|---|
| "not closed cleanly" | A VM was still running or saved, or Windows was hibernated. Shut both down fully and try again |
| "its parent … was changed" | Copy the lab folder again with every VM shut down |
| "more than one disk that could be the current one" | Add `--disk HYD-CM1=FILENAME` with the checkpoint you want |
| "Your account can't manage VMs yet" | Sign out and back in once after installing Lab Manager |
| No internet inside the lab | Check that HYD-GW1 is running. If your own network uses 192.168.16.x, it clashes with the lab's |
| D: isn't the setup CD | Look for the drive named **LABFIX** and use its letter |

`C:\lab-setup.log` on each server shows what the first-start script did.

## What's different from Hyper-V

- The VMs can't run VMs of their own, so the Credential Guard and Application Guard exercises need a real PC.
- Hyper-V checkpoints aren't brought over, only each VM's current state. Lab Manager can make new ones.
- Where the lab guide uses Hyper-V Manager, use Lab Manager or Virtual Machine Manager.

## How well tested this is

This is the method Shawn used to move the 25H2 kit to Zorin OS on an Intel laptop, and that lab still runs. The part that finds each VM's disks by itself is new and has only been tested on small sample disks. It hasn't been tried on an AMD computer. Keep the original lab folder until your VMs start properly.
